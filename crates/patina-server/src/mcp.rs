//! Remote MCP: the server's projects as Model Context Protocol tools at
//! `POST /mcp` (the Streamable HTTP transport, answering with JSON).
//!
//! An agent signs in like any other client, with `Authorization: Bearer
//! <token>` (or, from the browser build, the session cookie plus the CSRF
//! header). Every tool call is replayed as a request to the server's own
//! `/api/v1` routes with the caller's credentials, so an agent can see and
//! change exactly what its user can, through the same permission checks,
//! the same per-owner annotation rules and the same audit log. There is no
//! second policy to keep in step.
//!
//! The desktop app's own MCP server (`patina --mcp`) drives a viewer; this
//! one works on data and needs no viewer at all.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{FromRequestParts, Request, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use base64::Engine;
use serde_json::{Value, json};
use tower::ServiceExt;

use patina_core::review::Decision;

use crate::server::{CSRF_HEADER, Caller, Server, api};

/// Protocol versions spoken, newest first.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Patina server: whole-slide images in projects, organised by groups with \
OMERO-style permission levels. You act as the signed-in user and can do only what they may. Start \
with list_projects (each entry shows your access), then list_slides. Coordinates are level-0 slide \
pixels. Annotations are QuPath-compatible GeoJSON FeatureCollections; save_annotations needs the \
revision you read (a newer one on the server is a conflict, never an overwrite), and you may change \
only annotations your access allows. Every change is kept in the annotation history and audit log. \
Cell detection and measuring run on the server as background jobs (detect_cells, measure_cells): \
poll job_status, then read detections_summary. start_run does a step (detect, measure, slide_qc, \
phi_check, embed) on many slides at once; poll run_status. To set up a study: create_project, find the files \
with list_server_files, then register_slides with each slide's case, a dataset and tags (the tag \
needs-review queues slides for review). Registered slides are checked for PHI in a \
background job (phi_check runs it again); phi_status shows each slide's PHI status and set_phi can \
flag slides but never clear them. For a large review, phi_triage sorts slides into buckets by case \
and groups pipeline leaks by field; phi_certificate lists each slide's check and sign-off and says \
whether the set is complete. To work through a review queue: review_start, then for each slide \
in review_status look at it with get_region (and its Candidate boxes with get_annotations), record \
review_decide, and add Redact annotations with save_annotations where writing must be redacted; \
review_import_candidates adds a detector's regions and review_export returns the decisions as CSV \
and the Redact regions as GeoJSON. review_sheet shows what a person must answer on a slide before \
signing it off; suggest_answers puts an agent's suggested answer (with a reason) on its items for \
the reviewer to accept or overrule; only a person signs off. To look at slides with no window \
open, get_region gives any area as one picture (the whole slide, then closer; on a multichannel \
slide choose channels, and contrast region brings out faint marks; writing can be in one channel \
only, so when looking for it show every channel, also those the reply lists as not shown); \
viewed_regions says what has \
been looked at and how much of the slide and its edge that covers. suggest_triage then records how \
risky each slide looks (none, pen, look, text) with a reason, and a line for the case, for the \
reviewer to see; it approves nothing. To hand review out to people: create_workflow with \
reviewers (distribute true shares the cases out), assign_cases to move cases, workflow_status for \
progress (its grid gives each slide's state in every step); each reviewer sees their cases on My \
work (my_work). A workflow follows a template (list_templates, get_template; check_template checks \
TOML for a new one); only templates whose steps all exist can run. run_workflow_steps runs a \
workflow's automatic steps (slide QC, the PHI check, outlining and measuring CT) where they are ready; answer_step answers \
the person steps a template opens to agents (sign_off = \"any\"), never sign-offs or reviews. Public datasets: \
catalog_search, catalog_describe and catalog_slides find them; catalog_plan shows what a load \
would do and catalog_load loads slides (streamed, never copied) and their annotation layers into \
a project as a job. Slides are worth more with their patients' data (age, stage, grade, follow-up): \
patient_data lists the tables a project has and the studies that have none, with the next step for each. \
After loading or registering a study, look there, offer to fill the gap, and do it with \
add_published_patient_data (tables Patina knows) or import_patient_data (a table you found in the \
study's supplement or archive, or that the person has); find_patients then searches it. Figures: create_figure starts a multipanel figure at a journal's width, \
add_figure_panel adds slide regions (inset_of for magnified insets), get_figure lists the issues \
found against figure guidance and a draft legend, preview_figure shows it and export_figure \
gives PNG, TIFF or SVG at print resolution with legend and methods text. Your open Patina windows (and browser tabs that allow it) can be driven from \
here too: list_viewers, then viewer_tools and viewer_call (viewer_screenshot to look, window: true for the whole app, \
open_in_viewer to show a slide); on this computer's own server start_viewer opens Patina \
when no window is (viewer_call and open_in_viewer do too). Each change there is the person's to see and undo. \
When you read a slide shown in a window, post what you see there with viewer_call notes_post \
(and notes_start, notes_focus, notes_list, notes_end): your notes, findings and questions appear in the window's \
Notes panel and as pins on the slide. \
With no window, post_note (and start_notes, list_notes, update_note, end_notes) posts to a server \
slide directly: anyone with it open sees the notes live, and list_notes shows their replies and \
which findings they accepted. Pass your name as agent. wait_for_notes waits for a person to \
reply, review a finding, or pause, resume or stop your session (a paused or stopped session refuses your notes). \
This is patina-server; patina-desktop (`patina --mcp`) is the fallback that drives one window \
with no server.";

struct McpState {
    server: Arc<Server>,
    api: Router,
}

/// `/mcp`, for merging into the server's router.
pub fn routes(server: Arc<Server>) -> Router {
    let state = Arc::new(McpState {
        api: api(server.clone()),
        server,
    });
    Router::new()
        .route("/mcp", post(handle).get(no_stream).delete(no_stream))
        .with_state(state)
}

/// This server sends no messages of its own, so it offers no event stream.
async fn no_stream() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, "POST")],
        "this MCP server answers POSTs only",
    )
        .into_response()
}

/// One tool: name, description, input schema, whether it only reads, and
/// how it becomes an API request.
struct Tool {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    schema: fn() -> Value,
    read_only: bool,
    to_request: fn(&Value) -> Result<ApiCall, String>,
}

struct ApiCall {
    method: Method,
    path: String,
    body: Option<Value>,
    /// The reply is an image, returned as image content.
    image: bool,
    /// The reply is JSON carrying a file (`file_base64`, `mime`): the file
    /// goes back as image content (PNG) or an embedded resource, and the
    /// rest as text.
    file: bool,
    /// The reply is already an MCP result (a viewer's), returned as is.
    passthrough: bool,
    /// A path to download the file this call describes; the reply gets it
    /// as `download`, an absolute URL (N52).
    link: Option<String>,
}

impl ApiCall {
    fn get(path: String) -> Self {
        Self {
            method: Method::GET,
            path,
            body: None,
            image: false,
            file: false,
            passthrough: false,
            link: None,
        }
    }

    fn with(method: Method, path: String, body: Value) -> Self {
        Self {
            method,
            path,
            body: Some(body),
            image: false,
            file: false,
            passthrough: false,
            link: None,
        }
    }

    /// A viewer call: its MCP result comes back as is.
    fn relay(path: &str, body: Value) -> Self {
        Self {
            passthrough: true,
            ..Self::with(Method::POST, path.into(), body)
        }
    }
}

fn viewer_arg(a: &Value) -> Value {
    a.get("viewer").cloned().unwrap_or(Value::Null)
}

fn viewer_schema(extra: Value, required: &[&str]) -> Value {
    let mut p = json!({
        "viewer": { "type": "string", "description": "Viewer id from list_viewers; leave out when one is connected." }
    });
    if let (Some(p), Some(e)) = (p.as_object_mut(), extra.as_object()) {
        p.extend(e.clone());
    }
    props(p, required)
}

/// Percent-encode one path or query segment.
fn seg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn text(args: &Value, key: &str) -> Result<String, String> {
    args[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("{key} is required"))
}

fn number(args: &Value, key: &str) -> Result<u64, String> {
    args[key]
        .as_u64()
        .ok_or_else(|| format!("{key} must be a whole number"))
}

/// Of one project's patients, or of all the user may see.
fn of_patients(a: &Value, what: &str) -> Result<String, String> {
    let at = match a.get("project") {
        None | Some(Value::Null) => "/api/v1".into(),
        _ => project(a)?,
    };
    Ok(format!("{at}/patient-data/{what}"))
}

fn project(args: &Value) -> Result<String, String> {
    Ok(format!("/api/v1/projects/{}", seg(&text(args, "project")?)))
}

fn slide(args: &Value) -> Result<String, String> {
    Ok(format!(
        "{}/slides/{}",
        project(args)?,
        seg(&text(args, "slide")?)
    ))
}

/// The `anatomy` or `features` of one CT series.
fn on_series(args: &Value, what: &str) -> Result<String, String> {
    let (study, series) = (text(args, "study")?, text(args, "series")?);
    Ok(format!(
        "{}/{what}/{}/{}",
        project(args)?,
        seg(&study),
        seg(&series)
    ))
}

fn strings(args: &Value, key: &str) -> Value {
    match &args[key] {
        Value::Array(a) => Value::Array(a.iter().filter(|v| v.is_string()).cloned().collect()),
        _ => json!([]),
    }
}

fn props(p: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": p, "required": required })
}

fn p_schema() -> Value {
    props(
        json!({ "project": { "type": "string", "description": "Project id, from list_projects." } }),
        &["project"],
    )
}

fn ps_schema() -> Value {
    props(
        json!({
            "project": { "type": "string", "description": "Project id, from list_projects." },
            "slide": { "type": "string", "description": "Slide id, from list_slides." }
        }),
        &["project", "slide"],
    )
}

fn review_tag_schema() -> Value {
    props(
        json!({
            "project": { "type": "string", "description": "Project id, from list_projects." },
            "tag": { "type": "string", "description": "The queue's tag (default needs-review)." }
        }),
        &["project"],
    )
}

fn tag_query(args: &Value) -> String {
    match args["tag"].as_str() {
        Some(t) if !t.is_empty() => format!("?tag={}", seg(t)),
        _ => String::new(),
    }
}

fn empty_schema() -> Value {
    json!({ "type": "object", "properties": {} })
}

use patina_core::setup::{PHI_STATUS_HELP, SET_PHI_HELP, phi_by_agent};

fn ds_schema() -> Value {
    props(
        json!({
            "project": { "type": "string" },
            "dataset": { "type": "string", "description": "Dataset id, from list_datasets." },
            "slides": { "type": "array", "items": { "type": "string" } }
        }),
        &["project", "dataset", "slides"],
    )
}

fn catalog_load_schema() -> Value {
    props(
        json!({
            "project": { "type": "string", "description": "Project id, from list_projects." },
            "id": { "type": "string", "description": "Dataset id, from catalog_search." },
            "slides": { "type": "array", "items": { "type": "string" }, "description": "Slide names or file keys; all the dataset's when left out." },
            "where": { "type": "string", "description": "Only slides matching these terms, as catalog_slides takes them." },
            "filter": { "type": "string", "description": "Only slides with these words in a field." },
            "layers": { "type": "array", "items": { "type": "string" }, "description": "Layer ids; when left out, every layer but those catalog_describe marks on_request (their files are large); none when []." },
            "phi_check": { "type": "boolean", "description": "Check the slides for PHI as they load (default false: public data is marked public_source)." }
        }),
        &["project", "id"],
    )
}

fn catalog_call(a: &Value, verb: &str) -> Result<ApiCall, String> {
    let mut body = json!({ "phi_check": a["phi_check"].as_bool().unwrap_or(false) });
    for k in ["where", "filter"] {
        if let Some(v) = a[k].as_str() {
            body[k] = json!(v);
        }
    }
    for k in ["slides", "layers"] {
        if a[k].is_array() {
            body[k] = strings(a, k);
        }
    }
    Ok(ApiCall::with(
        Method::POST,
        format!("{}/catalog/{}/{verb}", project(a)?, seg(&text(a, "id")?)),
        body,
    ))
}

fn dataset_call(a: &Value, verb: &str) -> Result<ApiCall, String> {
    Ok(ApiCall::with(
        Method::POST,
        format!(
            "{}/datasets/{}/{verb}",
            project(a)?,
            seg(&text(a, "dataset")?)
        ),
        json!({ "slides": strings(a, "slides") }),
    ))
}

fn figure(args: &Value) -> Result<String, String> {
    Ok(format!(
        "{}/figures/{}",
        project(args)?,
        seg(&text(args, "figure")?)
    ))
}

/// The arguments, less those that went into the path.
fn rest(args: &Value, path_keys: &[&str]) -> Value {
    let mut b = args.clone();
    if let Some(o) = b.as_object_mut() {
        for k in path_keys {
            o.remove(*k);
        }
    }
    if b.is_null() { json!({}) } else { b }
}

fn render_query(a: &Value, keys: &[&str]) -> String {
    let mut q = Vec::new();
    for k in keys {
        match &a[*k] {
            Value::String(s) if !s.is_empty() => q.push(format!("{k}={}", seg(s))),
            Value::Number(n) => q.push(format!("{k}={n}")),
            _ => {}
        }
    }
    q.join("&")
}

/// Page settings, shared by create_figure and set_figure.
fn page_props() -> serde_json::Map<String, Value> {
    let ids: Vec<&str> = patina_figure::PRESETS.iter().map(|p| p.id).collect();
    let v = json!({
        "name": { "type": "string", "description": "The figure's name, e.g. Figure 2." },
        "preset": { "type": "string", "enum": ids, "description": "A journal page width: single 89 mm, one-half 120, one-half-wide 136, double 183 (default), a4 170, letter 165." },
        "width_mm": { "type": "number", "minimum": 20, "maximum": 500 },
        "columns": { "type": "integer", "minimum": 1, "maximum": 8, "description": "Most panels in a row (default 2). Rows are justified: panels in a row share a height." },
        "gutter_mm": { "type": "number", "minimum": 0, "maximum": 20 },
        "dpi": { "type": "number", "minimum": 72, "maximum": 1200, "description": "Export resolution (default 300)." },
        "font_pt": { "type": "number", "description": "Scale bar and caption text size (default 7)." },
        "letter_pt": { "type": "number", "description": "Panel letter size (default 8)." },
        "letters": { "type": "string", "enum": ["lower", "upper", "none"] }
    });
    match v {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

fn figure_ref_props() -> serde_json::Map<String, Value> {
    match json!({
        "project": { "type": "string", "description": "Project id, from list_projects." },
        "figure": { "type": "string", "description": "Figure id, from list_figures or create_figure." },
        "base_revision": { "type": "integer", "minimum": 0, "description": "The figure revision you read; a newer one on the server is a conflict. Optional." }
    }) {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

fn with_props(base: serde_json::Map<String, Value>, more: Value, required: &[&str]) -> Value {
    let mut m = base;
    if let Value::Object(o) = more {
        m.extend(o);
    }
    props(Value::Object(m), required)
}

fn panel_props() -> Value {
    json!({
        "panel": { "type": "string", "description": "Panel letter (a, b) or id (p1)." },
        "caption": { "type": "string", "description": "What the panel shows, for the legend: stain or markers and tissue." },
        "show_caption": { "type": "boolean", "description": "Also print the caption on the panel." },
        "channel_key": { "type": "boolean", "description": "Show the colour key of a multichannel panel (default true)." },
        "group": { "type": "string", "description": "Panels compared with each other share a group; their display settings should match." },
        "scale_bar": { "type": "boolean" },
        "scale_bar_um": { "type": "number", "description": "Scale bar length in µm; a round length is chosen when left out." },
        "scale_bar_position": { "type": "string", "enum": ["bottom-right", "bottom-left", "top-right", "top-left"] },
        "color": { "type": "string", "description": "Inset frame colour: #rrggbb, black, white, yellow, cyan or magenta." },
        "region": { "type": "array", "items": { "type": "number" }, "description": "[x, y, width, height] in level-0 slide pixels." },
        "channels": { "type": "array", "items": { "type": ["string", "integer"] }, "description": "Multichannel slides: the channels to show, by name or index." },
        "to": { "type": "integer", "minimum": 1, "description": "Move the panel to this position (from 1)." },
        "by": { "type": "integer", "description": "Move the panel by this many places (-1 earlier, 1 later)." },
        "mark": { "type": "object", "description": "Add a mark, in level-0 pixels: {arrow: [x0, y0, x1, y1]} pointing at x1, y1; {box: [x, y, w, h]}; or {text, at: [x, y]}; optional color." },
        "clear_marks": { "type": "boolean" }
    })
}

/// A notes anchor from a server tool's arguments: `region` is
/// `[x, y, width, height]` (as in the other tools), or `point` [x, y],
/// or `polygon` [[x, y], ...], in level-0 slide pixels.
fn note_anchor(a: &Value) -> Result<Option<Value>, String> {
    let given: Vec<&str> = ["region", "point", "polygon"]
        .into_iter()
        .filter(|k| !a[*k].is_null())
        .collect();
    let arg = match given.as_slice() {
        [] => return Ok(None),
        ["region"] => {
            let r: Vec<f64> = a["region"]
                .as_array()
                .map(|v| v.iter().filter_map(Value::as_f64).collect())
                .unwrap_or_default();
            if r.len() != 4 || r[2] < 0.0 || r[3] < 0.0 {
                return Err("region: [x, y, width, height] in level-0 slide pixels".into());
            }
            json!({ "region": [r[0], r[1], r[0] + r[2], r[1] + r[3]] })
        }
        [k] => json!({ *k: a[*k].clone() }),
        _ => return Err("give one of region, point or polygon".into()),
    };
    match patina_core::notes::parse_anchor(&arg)? {
        patina_core::notes::AnchorArg::Exact(x) => {
            serde_json::to_value(x).map(Some).map_err(|e| e.to_string())
        }
        _ => Err("region, point or polygon".into()),
    }
}

/// A notes change to POST, with the agent's name.
fn notes_call(a: &Value, mut body: Value) -> Result<ApiCall, String> {
    if let Some(name) = a["agent"].as_str() {
        body["agent"] = json!(name);
    }
    Ok(ApiCall::with(
        Method::POST,
        format!("{}/notes", slide(a)?),
        body,
    ))
}

const NOTE_KINDS: [&str; 6] = [
    "narration",
    "observation",
    "finding",
    "summary",
    "question",
    "reply",
];

/// A tool whose reply lists every slide or case of a project: which lists
/// (JSON pointers, sliced alike; "" is the whole reply) and how many rows
/// one reply holds unless the agent asks otherwise. Thousands of rows would
/// not fit in an agent's context.
struct Paged {
    tool: &'static str,
    lists: &'static [&'static str],
    rows: usize,
}

const PAGED: &[Paged] = &[
    Paged {
        tool: "list_slides",
        lists: &[""],
        rows: 300,
    },
    Paged {
        tool: "phi_status",
        lists: &[""],
        rows: 300,
    },
    Paged {
        tool: "phi_triage",
        lists: &["/by_case"],
        rows: 50,
    },
    Paged {
        tool: "phi_certificate",
        lists: &["/rows"],
        rows: 100,
    },
    Paged {
        tool: "review_status",
        lists: &["/slides"],
        rows: 200,
    },
    Paged {
        tool: "review_start",
        lists: &["/slides"],
        rows: 200,
    },
    Paged {
        tool: "create_workflow",
        lists: &["/case_rows", "/grid/cases"],
        rows: 40,
    },
    Paged {
        tool: "workflow_status",
        lists: &["/case_rows", "/grid/cases"],
        rows: 40,
    },
];

/// Cut a reply's lists to the page asked for. Returns `page` (total, offset,
/// returned and the next offset) when rows are missing from the reply.
fn cut_to_page(p: &Paged, args: &Value, v: &mut Value) -> Option<Value> {
    let get = |k: &str| args[k].as_u64().map(|n| n as usize);
    let (offset, limit) = (get("offset").unwrap_or(0), get("limit").unwrap_or(p.rows));
    let mut page = None;
    for list in p.lists {
        let Some(rows) = v.pointer_mut(list).and_then(Value::as_array_mut) else {
            continue;
        };
        let total = rows.len();
        rows.truncate(offset.saturating_add(limit));
        rows.drain(..offset.min(rows.len()));
        if rows.len() < total && page.is_none() {
            let end = offset + rows.len();
            page = Some(json!({
                "total": total,
                "offset": offset,
                "returned": rows.len(),
                "next_offset": (end < total && !rows.is_empty()).then_some(end),
            }));
        }
    }
    page
}

/// A tool's input schema, with `limit` and `offset` on the paged ones.
fn schema_of(t: &Tool) -> Value {
    let mut s = (t.schema)();
    if let Some(p) = PAGED.iter().find(|p| p.tool == t.name) {
        s["properties"]["limit"] = json!({ "type": "integer", "minimum": 1, "description": format!("Most rows in the reply (default {}). When there are more, page gives the total and next_offset; counts always cover them all.", p.rows) });
        s["properties"]["offset"] = json!({ "type": "integer", "minimum": 0, "description": "Rows to skip: next_offset from the reply before." });
    }
    s
}

const TOOLS: &[Tool] = &[
    Tool {
        name: "whoami",
        title: "Who am I",
        description: "The signed-in user and their groups, with each group's permission level and the user's role.",
        schema: empty_schema,
        read_only: true,
        to_request: |_| Ok(ApiCall::get("/api/v1/me".into())),
    },
    Tool {
        name: "list_projects",
        title: "List projects",
        description: "Projects the user may see, with group, owner, and the user's access (what they may do and why not).",
        schema: empty_schema,
        read_only: true,
        to_request: |_| Ok(ApiCall::get("/api/v1/projects".into())),
    },
    Tool {
        name: "project_access",
        title: "Project access",
        description: "What the user may do in one project: view, annotate, edit others' annotations, organise, administer, each with the reason when not.",
        schema: p_schema,
        read_only: true,
        to_request: |a| Ok(ApiCall::get(format!("{}/access", project(a)?))),
    },
    Tool {
        name: "list_slides",
        title: "List slides",
        description: "Slides in a project: id, name and the URI the server opens.",
        schema: p_schema,
        read_only: true,
        to_request: |a| Ok(ApiCall::get(format!("{}/slides", project(a)?))),
    },
    Tool {
        name: "get_slide",
        title: "Slide record",
        description: "One slide's record: name, description, pixel size, channel names, datasets, tags, key-value metadata and annotation counts.",
        schema: ps_schema,
        read_only: true,
        to_request: |a| Ok(ApiCall::get(slide(a)?)),
    },
    Tool {
        name: "slide_info",
        title: "Slide pixels",
        description: "A slide's size, pyramid levels (with downsample and tile grid), tile size, microns per pixel and channels.",
        schema: ps_schema,
        read_only: true,
        to_request: |a| Ok(ApiCall::get(format!("{}/info", slide(a)?))),
    },
    Tool {
        name: "get_tile",
        title: "Read a tile",
        description: "One tile of an RGB slide's pyramid as an image. Level 0 is full resolution; slide_info gives each level's tile grid. get_region is usually easier: any area at any zoom in one picture, and the only way to see a multichannel slide.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "slide": { "type": "string" },
                    "level": { "type": "integer", "minimum": 0 },
                    "col": { "type": "integer", "minimum": 0 },
                    "row": { "type": "integer", "minimum": 0 }
                }),
                &["project", "slide", "level", "col", "row"],
            )
        },
        read_only: true,
        to_request: |a| {
            let path = format!(
                "{}/tiles/{}/{}/{}",
                slide(a)?,
                number(a, "level")?,
                number(a, "col")?,
                number(a, "row")?
            );
            Ok(ApiCall {
                image: true,
                ..ApiCall::get(path)
            })
        },
    },
    Tool {
        name: "get_region",
        title: "Look at a region",
        description: "Any region of a slide as one picture, with no Patina window needed. Give region [x, y, width, height] in level-0 pixels, or annotation (an id from get_annotations, shown with a small margin); leave both out for the whole slide. max_size is the picture's longest side in pixels (default 1024, at most 1932); a small region is not enlarged beyond the scan. On a multichannel slide choose channels (names or indices, or objects with their own min, max and color) and contrast: saved (default) uses the slide's saved display, or auto when none is saved; auto ranges each channel over the slide; region stretches each channel to the values in this region, which brings out faint writing. On an RGB slide auto shows it as scanned. The reply says which region was shown, the pyramid level read, downsample and um_per_px (microns per pixel of the picture, null when the scan's pixel size is not known), the channels with their ranges, and channels_not_shown: writing can be in one channel only, and background channels (AF1, blank) are left out unless you name them. To find a point of the picture on the slide: region x + picture x * downsample. Every look is recorded (viewed_regions) and audited.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "slide": { "type": "string" },
                    "region": region_xywh(),
                    "annotation": { "type": "string", "description": "An annotation's id, instead of region." },
                    "max_size": { "type": "integer", "minimum": 1, "maximum": crate::regions::MAX_SIZE, "description": "Longest side of the picture in pixels (default 1024)." },
                    "channels": {
                        "type": "array",
                        "minItems": 1,
                        "description": "Channels to show, such as [\"DAPI\", 3, {\"channel\": \"CD8\", \"min\": 200, \"max\": 4000, \"color\": \"#ff0000\"}]; the slide's visible ones when left out.",
                        "items": { "anyOf": [
                            { "type": "string" },
                            { "type": "integer", "minimum": 0 },
                            { "type": "object", "properties": {
                                "channel": { "type": ["string", "integer"] },
                                "min": { "type": "number" },
                                "max": { "type": "number" },
                                "color": { "type": "string", "description": "#rrggbb" }
                            }, "required": ["channel"] }
                        ] }
                    },
                    "contrast": { "type": "string", "enum": ["saved", "auto", "region"] },
                    "format": { "type": "string", "enum": ["jpeg", "png"], "description": "jpeg (default), or png for exact pixels." }
                }),
                &["project", "slide"],
            )
        },
        read_only: true,
        to_request: |a| {
            let mut body = json!({});
            for k in [
                "region",
                "annotation",
                "max_size",
                "channels",
                "contrast",
                "format",
            ] {
                if let Some(v) = a.get(k).filter(|v| !v.is_null()) {
                    body[k] = v.clone();
                }
            }
            Ok(ApiCall {
                file: true,
                ..ApiCall::with(Method::POST, format!("{}/region", slide(a)?), body)
            })
        },
    },
    Tool {
        name: "viewed_regions",
        title: "What was looked at",
        description: "Which regions of a slide were looked at with get_region (or get_tile): when, by whom, at what zoom and with which channels, newest first, and coverage: the fraction (0 to 1) of the slide, and of a band along its edge where writing often is, seen at each zoom or finer; on a multichannel slide also channels_never_shown, the channels no view had on. Give um_per_px (or downsample) for one zoom, channel to count only views that showed it, since (a time such as 2026-12-22T15:04:05Z, or with an offset) for one session's views. Looking in the desktop app or the browser is not recorded.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "slide": { "type": "string" },
                    "um_per_px": { "type": "number", "exclusiveMinimum": 0 },
                    "downsample": { "type": "number", "exclusiveMinimum": 0 },
                    "channel": { "type": ["string", "integer"], "description": "Channel name or index." },
                    "since": { "type": "string" }
                }),
                &["project", "slide"],
            )
        },
        read_only: true,
        to_request: |a| {
            let q: Vec<String> = ["um_per_px", "downsample", "channel", "since"]
                .iter()
                .filter_map(|k| {
                    let v = match a.get(*k)? {
                        Value::Null => return None,
                        Value::String(s) => s.clone(),
                        v => v.to_string(),
                    };
                    Some(format!("{k}={}", seg(&v)))
                })
                .collect();
            Ok(ApiCall::get(format!("{}/views?{}", slide(a)?, q.join("&"))))
        },
    },
    Tool {
        name: "get_annotations",
        title: "Read annotations",
        description: "A slide's annotations as a GeoJSON FeatureCollection, with the revision to pass to save_annotations.",
        schema: ps_schema,
        read_only: true,
        to_request: |a| Ok(ApiCall::get(format!("{}/annotations", slide(a)?))),
    },
    Tool {
        name: "save_annotations",
        title: "Save annotations",
        description: "Replace a slide's annotations with a GeoJSON FeatureCollection. base_revision is the revision you read; if the server has a newer one the save is refused as a conflict. New features are stamped with your user as author; changing or deleting another user's feature needs that right in the project's group. Locked annotations cannot be changed or deleted until unlocked first.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "slide": { "type": "string" },
                    "features": { "type": "object", "description": "A GeoJSON FeatureCollection." },
                    "base_revision": { "type": "integer", "minimum": 0 }
                }),
                &["project", "slide", "features", "base_revision"],
            )
        },
        read_only: false,
        to_request: |a| {
            let body = json!({
                "features": a["features"],
                "base_revision": number(a, "base_revision")?,
            });
            Ok(ApiCall::with(
                Method::PUT,
                format!("{}/annotations", slide(a)?),
                body,
            ))
        },
    },
    Tool {
        name: "list_notes",
        title: "Read agent notes",
        description: "A slide's agent notes and their sessions: what agents posted (narration, observations, findings, questions, summaries), people's replies, and which findings people accepted or rejected (review.decision). Read it before you start, and again to see answers to your questions.",
        schema: ps_schema,
        read_only: true,
        to_request: |a| Ok(ApiCall::get(format!("{}/notes", slide(a)?))),
    },
    Tool {
        name: "start_notes",
        title: "Start a notes session",
        description: "Start a notes session on a slide, so people see your notes grouped under your name and goal in Patina's Notes panel. Optional: post_note starts one for you. Pass the same agent name to every notes tool.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "slide": { "type": "string" },
                    "title": { "type": "string", "description": "What you are doing, such as \"Metastasis screen\"." },
                    "goal": { "type": "string", "description": "What the person asked for, in their words." },
                    "agent": { "type": "string", "description": "Your name as people should see it, such as \"Claude Code\"." },
                    "model": { "type": "string" }
                }),
                &["project", "slide", "title"],
            )
        },
        read_only: false,
        to_request: |a| {
            notes_call(
                a,
                json!({ "op": "start", "title": a["title"], "goal": a["goal"].as_str().unwrap_or(""), "model": a["model"] }),
            )
        },
    },
    Tool {
        name: "post_note",
        title: "Post a note",
        description: "Post a note about a slide to Patina's Notes panel, where anyone with the slide open sees it live; anchored findings, questions and observations get a numbered pin on the slide. Say what you see and why, anchor claims to where you saw them, and post a finding for anything a person should check (they accept or reject it). Needs the right to annotate. Returns the note's id and session, and rev for wait_for_notes.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "slide": { "type": "string" },
                    "text": { "type": "string", "description": "Up to 4 KB of plain text." },
                    "kind": { "type": "string", "enum": NOTE_KINDS, "description": "Default observation; reply with reply_to." },
                    "region": { "type": "array", "items": { "type": "number" }, "description": "[x, y, width, height] in level-0 slide pixels." },
                    "point": { "type": "array", "items": { "type": "number" }, "description": "[x, y]" },
                    "polygon": { "type": "array", "items": { "type": "array", "items": { "type": "number" } }, "description": "[[x, y], ...], 3 or more points." },
                    "confidence": { "type": "string", "enum": ["low", "medium", "high"] },
                    "class": { "type": "string" },
                    "options": { "type": "array", "items": { "type": "string" }, "description": "For a question: up to 8 answers a person can pick." },
                    "reply_to": { "type": "string" },
                    "session": { "type": "string", "description": "Default your latest live session on this slide." },
                    "agent": { "type": "string", "description": "Your name as people should see it." }
                }),
                &["project", "slide", "text"],
            )
        },
        read_only: false,
        to_request: |a| {
            let mut body = json!({
                "op": "post",
                "text": a["text"],
                "kind": a["kind"],
                "anchor": note_anchor(a)?,
                "confidence": a["confidence"],
                "class": a["class"],
                "options": if a["options"].is_null() { json!([]) } else { a["options"].clone() },
                "reply_to": a["reply_to"],
                "session": a["session"],
            });
            // Fields left out take their defaults.
            if let Some(o) = body.as_object_mut() {
                o.retain(|_, v| !v.is_null());
            }
            notes_call(a, body)
        },
    },
    Tool {
        name: "update_note",
        title: "Change a note",
        description: "Change one of your notes: text, place (region, point or polygon), confidence or class. A finding a person has accepted or rejected can no longer be changed.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "slide": { "type": "string" },
                    "id": { "type": "string" },
                    "text": { "type": "string" },
                    "region": { "type": "array", "items": { "type": "number" }, "description": "[x, y, width, height]" },
                    "point": { "type": "array", "items": { "type": "number" } },
                    "polygon": { "type": "array", "items": { "type": "array", "items": { "type": "number" } } },
                    "confidence": { "type": ["string", "null"], "enum": ["low", "medium", "high", null] },
                    "class": { "type": ["string", "null"] },
                    "agent": { "type": "string" }
                }),
                &["project", "slide", "id"],
            )
        },
        read_only: false,
        to_request: |a| {
            let mut body = json!({ "op": "update", "id": a["id"] });
            if !a["text"].is_null() {
                body["text"] = a["text"].clone();
            }
            if let Some(anchor) = note_anchor(a)? {
                body["anchor"] = anchor;
            }
            for k in ["confidence", "class"] {
                if a.get(k).is_some() {
                    body[k] = a[k].clone();
                }
            }
            notes_call(a, body)
        },
    },
    Tool {
        name: "end_notes",
        title: "End a notes session",
        description: "End your notes session on a slide, with a closing summary of your read.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "slide": { "type": "string" },
                    "session": { "type": "string", "description": "Default your latest live one." },
                    "summary": { "type": "string" },
                    "agent": { "type": "string" }
                }),
                &["project", "slide"],
            )
        },
        read_only: false,
        to_request: |a| {
            let mut body = json!({ "op": "end" });
            for k in ["session", "summary"] {
                if !a[k].is_null() {
                    body[k] = a[k].clone();
                }
            }
            notes_call(a, body)
        },
    },
    Tool {
        name: "wait_for_notes",
        title: "Wait for people on a slide's notes",
        description: "Wait until someone replies or asks something on a slide's notes, accepts or rejects one of your findings, or pauses, resumes or stops your session (a paused or stopped session refuses your notes until resumed). Returns the notes and sessions that changed and rev, to pass as since next time; timed_out when nothing did. Post a question with post_note (kind question, options) and then wait for the reply here.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "slide": { "type": "string" },
                    "since": { "type": "integer", "minimum": 0, "description": "The rev a notes tool returned; default: now." },
                    "timeout": { "type": "number", "minimum": 0, "maximum": 100, "description": "Seconds (default 50)." },
                    "agent": { "type": "string", "description": "Your name, as you pass it to the other notes tools." }
                }),
                &["project", "slide"],
            )
        },
        read_only: true,
        to_request: |a| {
            let mut q = Vec::new();
            if let Some(v) = a["since"].as_u64() {
                q.push(format!("since={v}"));
            }
            if let Some(v) = a["timeout"].as_f64() {
                q.push(format!("timeout={v}"));
            }
            if let Some(v) = a["agent"].as_str() {
                q.push(format!("agent={}", seg(v)));
            }
            let q = if q.is_empty() {
                String::new()
            } else {
                format!("?{}", q.join("&"))
            };
            Ok(ApiCall::get(format!("{}/notes/changes{q}", slide(a)?)))
        },
    },
    Tool {
        name: "annotation_revisions",
        title: "Annotation history",
        description: "Every saved revision of a slide's annotations: who saved it, when, and how many features.",
        schema: ps_schema,
        read_only: true,
        to_request: |a| Ok(ApiCall::get(format!("{}/annotations/revisions", slide(a)?))),
    },
    Tool {
        name: "list_datasets",
        title: "List datasets",
        description: "A project's datasets and the slides in each.",
        schema: p_schema,
        read_only: true,
        to_request: |a| Ok(ApiCall::get(format!("{}/datasets", project(a)?))),
    },
    Tool {
        name: "list_tags",
        title: "List tags",
        description: "A project's tags and how many slides carry each.",
        schema: p_schema,
        read_only: true,
        to_request: |a| Ok(ApiCall::get(format!("{}/tags", project(a)?))),
    },
    Tool {
        name: "tag_slides",
        title: "Tag slides",
        description: "Add and remove tags on slides. Needs the right to annotate.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "slides": { "type": "array", "items": { "type": "string" } },
                    "add": { "type": "array", "items": { "type": "string" } },
                    "remove": { "type": "array", "items": { "type": "string" } }
                }),
                &["project", "slides"],
            )
        },
        read_only: false,
        to_request: |a| {
            let body = json!({
                "slides": strings(a, "slides"),
                "add": strings(a, "add"),
                "remove": strings(a, "remove"),
            });
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/tags/apply", project(a)?),
                body,
            ))
        },
    },
    Tool {
        name: "set_metadata",
        title: "Set key-value metadata",
        description: "Set key-value pairs on slides (source 'user'). Needs the right to annotate.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "slides": { "type": "array", "items": { "type": "string" } },
                    "pairs": {
                        "type": "object",
                        "description": "Keys and their values.",
                        "additionalProperties": { "type": "string" }
                    }
                }),
                &["project", "slides", "pairs"],
            )
        },
        read_only: false,
        to_request: |a| {
            let pairs: Vec<(String, String)> = a["pairs"]
                .as_object()
                .ok_or("pairs must be an object of strings")?
                .iter()
                .map(|(k, v)| {
                    let v = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
                    (k.clone(), v)
                })
                .collect();
            let body = json!({
                "slides": strings(a, "slides"),
                "source": patina_core::project::SOURCE_USER,
                "pairs": pairs,
            });
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/metadata/set", project(a)?),
                body,
            ))
        },
    },
    Tool {
        name: "patient_data",
        title: "Patient data of a project",
        description: "What a project knows about its patients: its tables (source, licence, rows, columns and which give a shared field), and missing: each study whose slides have no patient data, with the study's page and citation, some of its case names, and next, what to do about it. measured lists the numbers Patina measured on the scans and slides, such as the volume of an outlined organ: give a number's field to find_patients and summarise_patients. Look here after loading or registering a study.",
        schema: p_schema,
        read_only: true,
        to_request: |a| Ok(ApiCall::get(format!("{}/patient-data", project(a)?))),
    },
    Tool {
        name: "count_cells",
        title: "Count cells into the patient data",
        description: "Put the cells already detected on the project's slides into its patient data, a row for each slide, to compare between patients: how many, the share of each class and of each positive marker, and cells per mm² where the area searched is known. Counts all cells of a slide or, with within, only those inside the outlines of one annotation class, such as Tumor: give it to compare densities, because a whole slide has bare glass on it. With distances, measures instead how near the cells of one class lie to the nearest of another, how often they are neighbours against chance, and densities in bands along the border of an outline. Returns a job; poll job_status: its result names the table, the slides left out and those without a density, and why. Tell the person about both. Then patient_data lists the numbers under measured. Nobody has checked the cells of a model: say so. Counting again replaces the slides' earlier numbers. Needs the right to organise.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "within": { "type": "string", "description": "An annotation class, exactly as it is on the slides, such as Tumor." },
                    "distances": { "type": "object", "properties": patina_core::spatial::schema(), "description": "In place of counting, measure how the cells are arranged on each slide: two classes (from and to), a border, or both. within then goes in here. Each set of settings gets its own table." },
                    "groups": { "type": "object", "properties": patina_core::spatial::groups::schema(), "description": "In place of counting, put the cells in groups by the classes of the cells nearest to them (cellular neighbourhoods), and give the share of each group on each slide. The groups are learned on all the slides together, each slide counting the same. The job's result has them as groups: give them as like to find the same ones on other slides, or on an open slide." },
                    "slides": { "type": "array", "items": { "type": "string" }, "description": "Slide ids (default: every slide of the project)." }
                }),
                &["project"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/patient-data/cells", project(a)?),
                rest(a, &["project"]),
            ))
        },
    },
    Tool {
        name: "patient_fields",
        title: "Shared patient fields",
        description: "The fields that can be compared between studies: id, what each means, its unit or its values, with NCI Thesaurus codes. For the columns of import_patient_data and the conditions of find_patients.",
        schema: empty_schema,
        read_only: true,
        to_request: |_| Ok(ApiCall::get("/api/v1/patient-fields".into())),
    },
    Tool {
        name: "add_published_patient_data",
        title: "Add published patient data",
        description: "Add the patient and sample tables that the project's catalog studies published and Patina knows (patient_data lists them under published), read from the publisher now. Their columns are already mapped to the shared fields. Call it with dry_run first: each comes with its licence, citation and notes on what cannot be compared; tell the person about them. Needs the right to organise.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "tables": { "type": "array", "items": { "type": "string" }, "description": "Table ids (default: all there are for this project)." },
                    "dry_run": { "type": "boolean", "description": "Only report what each would add." }
                }),
                &["project"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/patient-data/published", project(a)?),
                rest(a, &["project"]),
            ))
        },
    },
    Tool {
        name: "import_patient_data",
        title: "Import patient data",
        description: "Import a table of patients or samples, given as text, joined to slides by their Case value. For a public study use a table its authors published (a supplement, cBioPortal, GEO, Zenodo, TCIA) and copy it exactly: never fill in values from a paper's text or from memory. Every column is kept as published, except those that look as if they identify a person, which are left out. Call it with dry_run first: it says how many patients match, and suggested lists columns that could give a shared field, how many values fit and which do not. Show the person what you would map, then pass the agreed ones as columns; none are mapped otherwise. The same name again replaces the table and keeps its mapping. Needs the right to organise.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "text": { "type": "string", "description": "The whole table: CSV, TSV or a cBioPortal clinical file, the column names in the first row." },
                    "name": { "type": "string", "description": "What to call it, such as: Table S1, Smith 2023." },
                    "patient": { "type": "string", "description": "The column that names the patient (default: the one with the most cases of this project)." },
                    "sample": { "type": "string", "description": "The column that names the sample, in a table of samples." },
                    "study": { "type": "array", "items": { "type": "string" }, "description": "Catalog dataset ids: the table is only about slides loaded from these. Give it for every table of a public study." },
                    "columns": { "type": "array", "description": "Which columns give a shared field (patient_fields). Check each against the study's own description of its columns.", "items": { "type": "object", "required": ["source", "field"], "properties": {
                        "source": { "type": "string", "description": "The column, exactly as the table names it." },
                        "field": { "type": "string", "description": "A field's id." },
                        "detail": { "type": "string", "description": "What has to be known to compare it: pathologic, at diagnosis, the grading system." },
                        "values": { "type": "object", "description": "Published values and the field's value each stands for, such as {\"1\": \"male\"}. An empty text means not stated; * is every value not named.", "additionalProperties": { "type": "string" } },
                        "scale": { "type": "number", "description": "What to multiply a number by to get the field's unit: 30.4375 for months to days." }
                    } } },
                    "page": { "type": "string", "description": "The web page the table comes from." },
                    "licence": { "type": "string", "description": "The licence of the table itself, as its page states it." },
                    "citation": { "type": "string", "description": "The paper or dataset to cite for it." },
                    "dry_run": { "type": "boolean", "description": "Only report what would be imported." }
                }),
                &["project", "text", "name"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/patient-data/import", project(a)?),
                rest(a, &["project"]),
            ))
        },
    },
    Tool {
        name: "find_patients",
        title: "Find patients",
        description: "A project's patients with their slides, scans, samples and shared values, for all studies in it. Each value has the published words beside the comparable one, and detail says what to know before comparing. A value of null was published but does not fit the field.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects. Leave it out to search every project the user may see: a public study's patient is then counted once, each patient lists the projects they are in, and projects says which were read." },
                    "where": { "type": "array", "description": "Conditions on shared fields; all must hold. A patient whose value is not stated, or cannot be compared, passes none.", "items": { "type": "object", "required": ["key", "op"], "properties": {
                        "key": { "type": "string", "description": "A field's id, from patient_fields." },
                        "op": { "type": "string", "enum": ["=", "!=", "<", "<=", ">", ">=", "contains", "exists"] },
                        "value": { "type": "string" }
                    } } },
                    "filters": { "type": "array", "description": "Conditions on shared fields; all must hold.", "items": { "type": "object", "required": ["field"], "properties": {
                        "field": { "type": "string", "description": "A field's id, from patient_fields; study (the catalog dataset; own is none); or a measured number's field, from patient_data." },
                        "any": { "type": "array", "items": { "type": "string" }, "description": "Any of these values. A stage takes its parts too: III finds IIIA." },
                        "from": { "type": "number", "description": "A number from here." },
                        "to": { "type": "number", "description": "And below this." },
                        "missing": { "type": "boolean", "description": "Also patients with no value stated." }
                    } } },
                    "text": { "type": "string", "description": "Part of a patient's name." },
                    "measured": { "type": "array", "items": { "type": "string" }, "description": "Measured numbers to give with each patient, by their field from patient_data (from projects.measured without a project). One for each scan or slide, with its unit, who outlined it and whether a person checked that: never pick one or take a mean without saying so." },
                    "checked": { "type": "boolean", "description": "Only measured numbers whose outline a person checked." },
                    "sort": { "type": "string", "description": "A field or measured number to sort by (default: the patient's name)." },
                    "down": { "type": "boolean", "description": "Largest first." },
                    "limit": { "type": "integer", "description": "Default 50." },
                    "offset": { "type": "integer" }
                }),
                &[],
            )
        },
        read_only: true,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                of_patients(a, "find")?,
                rest(a, &["project"]),
            ))
        },
    },
    Tool {
        name: "summarise_patients",
        title: "Summarise patients",
        description: "How many patients have each value of the shared fields, of all and of those who fit the filters, and how long they lived (Kaplan-Meier curves, with a log-rank p when split). Say how many have no value stated, and that survival is not adjusted for anything. Groups under 10 patients say little. For the patients themselves use find_patients.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects. Leave it out to search every project the user may see: a public study's patient is then counted once, each patient lists the projects they are in, and projects says which were read." },
                    "filters": { "type": "array", "description": "Conditions on shared fields; all must hold.", "items": { "type": "object", "required": ["field"], "properties": {
                        "field": { "type": "string", "description": "A field's id, from patient_fields; study (the catalog dataset; own is none); or a measured number's field, from patient_data." },
                        "any": { "type": "array", "items": { "type": "string" }, "description": "Any of these values. A stage takes its parts too: III finds IIIA." },
                        "from": { "type": "number", "description": "A number from here." },
                        "to": { "type": "number", "description": "And below this." },
                        "missing": { "type": "boolean", "description": "Also patients with no value stated." }
                    } } },
                    "measured": { "type": "array", "items": { "type": "string" }, "description": "Measured numbers to chart as well, by their field from patient_data. Say how many of the outlines a person checked: each chart's note has it." },
                    "checked": { "type": "boolean", "description": "Only measured numbers whose outline a person checked." },
                    "x": { "type": "string", "description": "With y, two number fields or measured numbers: points lists both for each patient, once for each scan that was measured." },
                    "y": { "type": "string" },
                    "by": { "type": "string", "description": "Split survival by this field, or group: the patients who fit against all others. A number is split at its median." }
                }),
                &[],
            )
        },
        read_only: true,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                of_patients(a, "summary")?,
                rest(a, &["project"]),
            ))
        },
    },
    Tool {
        name: "create_project",
        title: "Create a project",
        description: "Create a project in one of the user's groups (say which when they are in several; whoami lists them). The user owns it. Returns the project, with its id.",
        schema: || {
            props(
                json!({
                    "name": { "type": "string" },
                    "description": { "type": "string" },
                    "group": { "type": "string", "description": "Group name; optional when the user is in exactly one group." }
                }),
                &["name"],
            )
        },
        read_only: false,
        to_request: |a| {
            let mut body = json!({ "name": text(a, "name")? });
            for k in ["description", "group"] {
                if let Some(v) = a[k].as_str() {
                    body[k] = json!(v);
                }
            }
            Ok(ApiCall::with(Method::POST, "/api/v1/projects".into(), body))
        },
    },
    Tool {
        name: "list_server_files",
        title: "Browse the server's slide folders",
        description: "Files the server can register as slides. With no dir, the slide folders themselves; with dir, that folder's subfolders and slide files (OME-Zarr folders count as files). Pass a file's path to register_slides.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string", "description": "A folder path, as an earlier call returned it." }
                }
            })
        },
        read_only: true,
        to_request: |a| {
            Ok(ApiCall::get(match a["dir"].as_str() {
                Some(d) if !d.is_empty() => format!("/api/v1/files?dir={}", seg(d)),
                _ => "/api/v1/files".into(),
            }))
        },
    },
    Tool {
        name: "register_slides",
        title: "Add slides with their cases",
        description: "Add server files to a project as slides, each with its case (kept as the 'Case' key-value) and optional key-values, and put them all in a dataset (by id or name; created if missing) and under tags. Each file is opened first; a file already in the project is reused, not added twice, so a retry is safe. One bad file does not stop the rest: the reply lists each file's slide id or error. At most 200 files per call. Tag slides 'needs-review' to queue them for people to review. Needs the rights to organise and annotate.",
        schema: || patina_core::setup::register_schema(true, "File path from list_server_files."),
        read_only: false,
        to_request: |a| {
            let slides = a["slides"]
                .as_array()
                .filter(|v| !v.is_empty())
                .ok_or("slides must be a non-empty list of {path, case, ...}")?;
            let mut body = json!({ "slides": slides, "tags": strings(a, "tags") });
            if let Some(d) = a["dataset"].as_str() {
                body["dataset"] = json!(d);
            }
            if let Some(s) = a["source"].as_str() {
                body["source"] = json!(s);
            }
            if let Some(c) = a["phi_check"].as_bool() {
                body["phi_check"] = json!(c);
            }
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/slides/register", project(a)?),
                body,
            ))
        },
    },
    Tool {
        name: "create_dataset",
        title: "Create a dataset",
        description: "Create a dataset (a named group of slides; a slide may be in several) in a project. Needs the right to organise.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "name": { "type": "string" },
                    "description": { "type": "string" }
                }),
                &["project", "name"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/datasets", project(a)?),
                json!({
                    "name": text(a, "name")?,
                    "description": a["description"].as_str().unwrap_or(""),
                }),
            ))
        },
    },
    Tool {
        name: "link_slides",
        title: "Add slides to a dataset",
        description: "Put slides in a dataset (by dataset id, from list_datasets). Needs the right to organise.",
        schema: ds_schema,
        read_only: false,
        to_request: |a| dataset_call(a, "link"),
    },
    Tool {
        name: "unlink_slides",
        title: "Take slides out of a dataset",
        description: "Take slides out of a dataset; the slides stay in the project. Needs the right to organise.",
        schema: ds_schema,
        read_only: false,
        to_request: |a| dataset_call(a, "unlink"),
    },
    Tool {
        name: "phi_status",
        title: "PHI status",
        description: PHI_STATUS_HELP,
        schema: p_schema,
        read_only: true,
        to_request: |a| Ok(ApiCall::get(format!("{}/phi", project(a)?))),
    },
    Tool {
        name: "set_phi",
        title: "Set PHI status",
        description: SET_PHI_HELP,
        schema: || patina_core::setup::set_phi_schema(true, "Slide ids, from list_slides."),
        read_only: false,
        to_request: |a| {
            let state = text(a, "state")?;
            phi_by_agent(&state)?;
            Ok(ApiCall::with(
                Method::PUT,
                format!("{}/phi", project(a)?),
                json!({
                    "slides": strings(a, "slides"),
                    "state": state,
                    "reason": a["reason"].as_str().unwrap_or(""),
                }),
            ))
        },
    },
    Tool {
        name: "phi_check",
        title: "Check slides for PHI",
        description: "Check slides on the server for PHI again (every slide in the project when none are named): metadata, file names, label and macro text and barcodes, and writing on the slide. New slides are checked when they are added. Results stay with each slide: pairs under source phi (with a masked report), the tag needs-review when flagged, Candidate boxes where writing is, and the PHI status flagged or no_findings (a person's contains_phi or deidentified is kept). Returns a job; poll job_status. Needs the right to annotate.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "slides": { "type": "array", "items": { "type": "string" }, "description": "Slide ids; all of the project's when left out." }
                }),
                &["project"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/phi/check", project(a)?),
                json!({ "slides": strings(a, "slides") }),
            ))
        },
    },
    Tool {
        name: "phi_triage",
        title: "PHI triage",
        description: "Sort a project's slides into PHI triage buckets from their stored checks, riskiest first: not_checked, writing (possible writing or text on the slide itself), leak (a metadata field, the file name or a label, macro or thumbnail flagged: in files a de-identification pipeline made, something it should have removed), look (an agent's triage could not settle something), marks (only pen marks), clean (nothing found: a person signs these off together from My work) and signed_off. Returns counts per bucket (slides and cases), every case with its worst bucket and its slides (bucket, findings, kinds, PHI status), and leaks grouped by kind and field across all slides with how many slides each touched and example names, so a pipeline fault shows once. A slide an agent triaged (suggest_triage) is in the riskier of the check's bucket and the agent's, lists both, and says in disagree which saw more. Masked values only. Use it to plan a review: tag slides by bucket (tag_slides), suggest answers on marks and leaks (suggest_answers), and report the leaks to whoever runs the pipeline.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "examples": { "type": "integer", "description": "Example slide names per leak (default 5, at most 50)." }
                }),
                &["project"],
            )
        },
        read_only: true,
        to_request: |a| {
            let mut path = format!("{}/phi/triage", project(a)?);
            if let Some(n) = a["examples"].as_u64() {
                path += &format!("?examples={n}");
            }
            Ok(ApiCall::get(path))
        },
    },
    Tool {
        name: "phi_certificate",
        title: "PHI certificate",
        description: "A project's PHI certificate: every slide with its case, the file's fingerprint (size and SHA-256 of its start) as checked, when and under which rules it was checked, how many findings, its PHI status, who signed it off and when, any second check and any de-identified copy, the agent's triage tier with who and when, how many suggested answers the person's answers match (suggestions_accepted) or differ from (suggestions_overruled), and whether it was signed off with its whole case (case_approval); and whether the set is complete (every slide signed off and every slide needing a copy has one). format csv adds the rows as CSV text; verify true fingerprints every file again and marks those changed since their check (file_changed), which makes the set incomplete until they are checked and signed off again. Read only; each call is in the audit log.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "format": { "type": "string", "enum": ["json", "csv"], "description": "csv adds the rows as CSV text (default json)." },
                    "verify": { "type": "boolean", "description": "Fingerprint every file again (slower: reads the start and end of each file)." }
                }),
                &["project"],
            )
        },
        read_only: true,
        to_request: |a| {
            let mut q = Vec::new();
            if a["format"].as_str() == Some("csv") {
                q.push("format=csv");
            }
            if a["verify"].as_bool() == Some(true) {
                q.push("verify=true");
            }
            let mut path = format!("{}/phi/certificate", project(a)?);
            if !q.is_empty() {
                path += &format!("?{}", q.join("&"));
            }
            Ok(ApiCall::get(path))
        },
    },
    Tool {
        name: "catalog_search",
        title: "Search the data catalog",
        description: "Search the public datasets this server can load (slides streamed from where they are published, never copied): words, plus facet:value terms (loads, has, organ, stain, modality, licence, access, source, state; access:open leaves out datasets each person needs their own account for, which only a server that takes those accounts can load; has:annotations finds datasets with annotation layers). Returns each dataset's summary and the facet counts. Then catalog_describe, catalog_slides, catalog_plan and catalog_load.",
        schema: || {
            props(
                json!({ "query": { "type": "string", "description": "Words and facet:value terms, e.g. 'breast has:annotations licence:open'. Empty lists every dataset." } }),
                &[],
            )
        },
        read_only: true,
        to_request: |a| {
            Ok(ApiCall::get(format!(
                "/api/v1/catalog?q={}",
                seg(a["query"].as_str().unwrap_or(""))
            )))
        },
    },
    Tool {
        name: "catalog_describe",
        title: "Describe a catalog dataset",
        description: "One catalog dataset: licence and terms, citation, how its files map to slides, its annotation layers (what each becomes in Patina: annotations or detections, and how many slides it covers) and, once resolved, how many slides and bytes it has.",
        schema: || {
            props(
                json!({ "id": { "type": "string", "description": "Dataset id, from catalog_search." } }),
                &["id"],
            )
        },
        read_only: true,
        to_request: |a| {
            Ok(ApiCall::get(format!(
                "/api/v1/catalog/{}",
                seg(&text(a, "id")?)
            )))
        },
    },
    Tool {
        name: "catalog_slides",
        title: "A catalog dataset's slides",
        description: "A catalog dataset's slides with their fields (case, label, stain, organ, objective and the rest), narrowed by where terms such as 'organ:ovary -fixative:formalin objective:>=40' or filter words; the total, bytes and field facets count every match, slides lists the first limit. The first call lists the dataset's files at its source (a few seconds).",
        schema: || {
            props(
                json!({
                    "id": { "type": "string", "description": "Dataset id." },
                    "where": { "type": "string", "description": "field:value terms; -field:value excludes; numeric fields take >, >=, <, <=." },
                    "filter": { "type": "string", "description": "Words to find in any field." },
                    "limit": { "type": "integer", "description": "Slides to list (default 50)." }
                }),
                &["id"],
            )
        },
        read_only: true,
        to_request: |a| {
            let mut q = Vec::new();
            for k in ["where", "filter"] {
                if let Some(v) = a[k].as_str().filter(|v| !v.is_empty()) {
                    q.push(format!("{k}={}", seg(v)));
                }
            }
            if let Some(n) = a["limit"].as_u64() {
                q.push(format!("limit={n}"));
            }
            Ok(ApiCall::get(format!(
                "/api/v1/catalog/{}/slides?{}",
                seg(&text(a, "id")?),
                q.join("&")
            )))
        },
    },
    Tool {
        name: "catalog_channels",
        title: "A catalog dataset's channel names",
        description: "The channel names in a multiplex dataset's files, to draft a mapping (clean names) from: each name with how many slides have it, the marker it most likely is, the antibody the file records and what to look at twice; and the panels (sets of channels) with their slides. Reads slide headers at the source, a second or two per slide, no pixels. With draft, also returns a mapping file to start from: fill in dyes, purposes and groups from the paper, cite a table, figure or page for each fact, and leave what no source supports in the row's question. Then catalog_check_mapping.",
        schema: || {
            props(
                json!({
                    "id": { "type": "string", "description": "Dataset id." },
                    "slides": { "type": "integer", "description": "Slides to read (default 12, up to 200). Read them all before finishing a mapping." },
                    "draft": { "type": "boolean", "description": "Also return a mapping file to start from." }
                }),
                &["id"],
            )
        },
        read_only: true,
        to_request: |a| {
            let mut q = vec![format!("draft={}", a["draft"].as_bool().unwrap_or(false))];
            if let Some(n) = a["slides"].as_u64() {
                q.push(format!("slides={n}"));
            }
            Ok(ApiCall::get(format!(
                "/api/v1/catalog/{}/channels?{}",
                seg(&text(a, "id")?),
                q.join("&")
            )))
        },
    },
    Tool {
        name: "catalog_check_mapping",
        title: "Check a dataset's mapping file",
        description: "Check a mapping file (TOML, docs/reference/mappings.md) for a catalog dataset: names it does not cover, unknown markers, two channels of a slide with one name, facts without a source, antibodies that differ from the file's record; and the rows that wait for a person. Nothing is saved. A finished file goes to catalog/mappings/ in a pull request, and a person merging it is the approval.",
        schema: || {
            props(
                json!({
                    "id": { "type": "string", "description": "Dataset id." },
                    "text": { "type": "string", "description": "The whole mapping file." },
                    "files": { "type": "boolean", "description": "Also compare with the channel names in the dataset's files (default false)." },
                    "slides": { "type": "integer", "description": "Slides to read for that (default 12, up to 200)." }
                }),
                &["id", "text"],
            )
        },
        read_only: true,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("/api/v1/catalog/{}/mapping/check", seg(&text(a, "id")?)),
                rest(a, &["id"]),
            ))
        },
    },
    Tool {
        name: "catalog_plan",
        title: "Plan a catalog load",
        description: "What catalog_load with the same arguments would do, without doing it: slides and cases, the project datasets they go into (one per catalog label), bytes streamed (nothing is copied), download-only slides left out, each annotation layer's slides and the bytes still to fetch against the server's free space, and the PHI state the slides get (public_source unless phi_check).",
        schema: catalog_load_schema,
        read_only: true,
        to_request: |a| catalog_call(a, "plan"),
    },
    Tool {
        name: "catalog_load",
        title: "Load a catalog dataset",
        description: "Load a catalog dataset's slides (all, or those named or matching where/filter) into a project, streamed from where they are published, each with its case, a dataset per catalog label and the catalog's key-values; then put the dataset's annotation layers on them (all but those marked on_request, unless layers names some; [] for none): outlines become annotations, cell segmentations become detections. Public data is not checked for PHI unless phi_check is true; its slides are marked public_source. Any size may be loaded. Returns a job; poll job_status, cancel_job stops it between slides. Needs the right to organise and annotate.",
        schema: catalog_load_schema,
        read_only: false,
        to_request: |a| catalog_call(a, "load"),
    },
    Tool {
        name: "catalog_keep_copy",
        title: "Keep a study on the server",
        description: "Keep a copy of a catalog study (or the slides named or matching where/filter) on the server's own storage. It returns at once: slides go on streaming, the files download in the background (checked, resumed after a restart), and each slide already loaded in a project is read from its file once that is there, with its annotations and links unchanged. Slides people open are fetched first. Refused when it does not fit with 1 GB to spare. Calling it again with other slides adds them. Follow with catalog_copies. Administrators only.",
        schema: || {
            props(
                json!({
                    "id": { "type": "string", "description": "Dataset id, from catalog_search." },
                    "slides": { "type": "array", "items": { "type": "string" }, "description": "Slide names or file keys; the whole study when left out." },
                    "where": { "type": "string", "description": "Only slides matching these terms, as catalog_slides takes them." },
                    "filter": { "type": "string", "description": "Only slides with these words in a field." },
                    "layers": { "type": "array", "items": { "type": "string" }, "description": "Layer ids whose files come too; when left out, every layer but those marked on_request; none when []." },
                    "folder": { "type": "string", "description": "A folder in a shared-folder storage location the server can write to, such as loc://archive/public; the server's data folder when left out." }
                }),
                &["id"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("/api/v1/catalog/{}/copy", seg(&text(a, "id")?)),
                rest(a, &["id"]),
            ))
        },
    },
    Tool {
        name: "catalog_copies",
        title: "Studies kept on the server",
        description: "The catalog studies kept on the server's storage: folder, state (checking, downloading, waiting, paused, incomplete, complete), files and bytes done of the total, speed, why one waits, and files that could not be had. Administrators only.",
        schema: || props(json!({}), &[]),
        read_only: true,
        to_request: |_| Ok(ApiCall::get("/api/v1/catalog/copies".into())),
    },
    Tool {
        name: "catalog_pause_copy",
        title: "Pause a study's download",
        description: "Pause the download of a study kept on the server (paused true, the default) or carry on with it (false, which also tries failed files again). What is there stays and is used. Administrators only.",
        schema: || {
            props(
                json!({
                    "id": { "type": "string", "description": "Dataset id." },
                    "paused": { "type": "boolean", "description": "true pauses (default), false carries on." }
                }),
                &["id"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::PATCH,
                format!("/api/v1/catalog/{}/copy", seg(&text(a, "id")?)),
                json!({ "paused": a["paused"].as_bool().unwrap_or(true) }),
            ))
        },
    },
    Tool {
        name: "review_status",
        title: "Review queue",
        description: "A project's review queue: the slides with one tag (default needs-review) in queue order, each with its decision (pen-mark, text, clear or unsure), note, who decided and when; counts per decision; and the next undecided slide. The same queue the desktop viewer's review panel works through.",
        schema: review_tag_schema,
        read_only: true,
        to_request: |a| {
            Ok(ApiCall::get(format!(
                "{}/review{}",
                project(a)?,
                tag_query(a)
            )))
        },
    },
    Tool {
        name: "review_start",
        title: "Start a review",
        description: "Start or resume a review queue of the project's slides with one tag (default needs-review): fixes the queue order (slides already in the queue keep their place, new ones follow by name; reshuffle orders all afresh). Returns the queue, as review_status does. Needs the right to annotate.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "tag": { "type": "string", "description": "Slides with this tag form the queue (default needs-review)." },
                    "reshuffle": { "type": "boolean", "description": "Order every slide afresh, not only ones without a place." }
                }),
                &["project"],
            )
        },
        read_only: false,
        to_request: |a| {
            let mut body = json!({ "reshuffle": a["reshuffle"].as_bool().unwrap_or(false) });
            if let Some(t) = a["tag"].as_str() {
                body["tag"] = json!(t);
            }
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/review/start", project(a)?),
                body,
            ))
        },
    },
    Tool {
        name: "review_decide",
        title: "Record a review decision",
        description: "Record a decision on one queue slide: pen-mark (marker ink only, nothing to redact), text (writing that must be redacted; add Redact annotations over it with save_annotations), clear (nothing written) or unsure (needs a second look), with an optional note. Kept as the slide's review.* key-values with who and when; deciding again replaces it. Returns the counts and the next undecided slide. Needs the right to annotate.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "slide": { "type": "string", "description": "Slide id (or a name unique in the queue)." },
                    "decision": { "type": "string", "enum": Decision::ALL.map(Decision::id) },
                    "note": { "type": "string" },
                    "tag": { "type": "string", "description": "The queue's tag (default needs-review)." }
                }),
                &["project", "slide", "decision"],
            )
        },
        read_only: false,
        to_request: |a| {
            let mut body = json!({
                "slide": text(a, "slide")?,
                "decision": text(a, "decision")?,
            });
            for k in ["note", "tag"] {
                if let Some(v) = a[k].as_str() {
                    body[k] = json!(v);
                }
            }
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/review/decide", project(a)?),
                body,
            ))
        },
    },
    Tool {
        name: "review_export",
        title: "Export review decisions",
        description: "The queue's decisions as CSV text (order, slide id, name, uri, decision, note, decided_by, decided_at) and every annotation of class Redact on queue slides as one GeoJSON FeatureCollection, each feature naming its slide in properties.slide and properties.slide_id.",
        schema: review_tag_schema,
        read_only: true,
        to_request: |a| {
            Ok(ApiCall::get(format!(
                "{}/review/export{}",
                project(a)?,
                tag_query(a)
            )))
        },
    },
    Tool {
        name: "review_sheet",
        title: "PHI decision sheet",
        description: "One slide's PHI decision sheet: every finding of its PHI check as a numbered item (metadata fields, label, macro, marks on the slide), each with a plain-language reason, the masked value, the answers it takes the answer a reviewer gave and any agent's suggestion (suggest_answers); plus the outcome so far (answered, unsure, whether the slide contains PHI and what a de-identified copy would remove) and any sign-off. Read only: answering and signing off are for a person in the viewer.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "slide": { "type": "string", "description": "Slide id (or a name unique in the project)." }
                }),
                &["project", "slide"],
            )
        },
        read_only: true,
        to_request: |a| {
            Ok(ApiCall::get(format!(
                "{}/review/sheet?slide={}",
                project(a)?,
                seg(&text(a, "slide")?)
            )))
        },
    },
    Tool {
        name: "suggest_answers",
        title: "Suggest PHI sheet answers",
        description: "Suggest answers to items on one slide's PHI decision sheet (review_sheet), each with a reason the reviewer reads: for triaging a large review so a person confirms rather than starts from nothing. suggestions is a list of {key, answer, why}: key as the sheet lists it, answer one the item takes (strip/keep for fields, drop/keep/crop for the label and macro, redact/pen_mark/dismiss for marks, unsure), or null to take a suggestion back. A suggestion is never an answer: the person accepts it or answers otherwise, and only a person signs off. Judge from the masked values and reasons the sheet gives. Refused on a slide not yet checked or already signed off. Needs the right to annotate.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "slide": { "type": "string", "description": "Slide id (or a name unique in the project)." },
                    "suggestions": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "key": { "type": "string", "description": "The item's key, from review_sheet." },
                                "answer": { "type": ["string", "null"], "enum": ["strip", "keep", "drop", "crop", "redact", "pen_mark", "dismiss", "unsure", null] },
                                "why": { "type": "string", "description": "One sentence for the reviewer." }
                            },
                            "required": ["key", "answer"]
                        }
                    }
                }),
                &["project", "slide", "suggestions"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/review/suggest", project(a)?),
                json!({ "slide": text(a, "slide")?, "suggestions": a["suggestions"].clone() }),
            ))
        },
    },
    Tool {
        name: "suggest_triage",
        title: "Suggest a triage",
        description: "Record how risky slides look before a person reviews them, and a line on their case. slides is a list of {slide, tier, why}: none (nothing that could identify anyone), pen (pen marks, no characters), look (you could not settle it) or text (writing, a label, a sticker); why is one line for the reviewer. Do not copy names, dates or numbers you read into why or summary: say what kind of writing it is and where. case with summary adds one line on the whole case; its tier is the riskiest of its slides' unless case_tier sets a higher one. Say which agent and model you are, and your prompt_version. The reviewer sees it on the decision sheet and in the case bar. It answers nothing on the sheet, changes no PHI status and signs nothing off; calling again replaces your last call until the slide is signed off. Needs the right to annotate.",
        schema: || {
            let tiers = json!(
                patina_core::review_triage::Tier::ALL.map(patina_core::review_triage::Tier::id)
            );
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "slides": {
                        "type": "array",
                        "maxItems": patina_core::review_triage::MAX_SLIDES,
                        "items": {
                            "type": "object",
                            "properties": {
                                "slide": { "type": "string", "description": "Slide id (or a name unique in the project)." },
                                "tier": { "type": "string", "enum": tiers },
                                "why": { "type": "string", "description": "One line for the reviewer." }
                            },
                            "required": ["slide", "tier", "why"]
                        }
                    },
                    "case": { "type": "string", "description": "The case summary is about." },
                    "summary": { "type": "string", "description": "One line on the case." },
                    "case_tier": { "type": "string", "enum": tiers, "description": "Only to rate the case higher than its slides." },
                    "agent": { "type": "string", "description": "Your name." },
                    "model": { "type": "string", "description": "The model you run on." },
                    "prompt_version": { "type": "string", "description": "The version of your instructions." }
                }),
                &["project", "agent", "model"],
            )
        },
        read_only: false,
        to_request: |a| {
            let mut body = a.clone();
            if let Some(o) = body.as_object_mut() {
                o.remove("project");
                o.retain(|_, v| !v.is_null());
            }
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/review/triage", project(a)?),
                body,
            ))
        },
    },
    Tool {
        name: "create_workflow",
        title: "Set up a workflow",
        description: "Set up a workflow on a project (a PHI review unless template names another runnable template from list_templates; ct-anatomy works on every CT series of the project's DICOM archive, with its slides in what follows being those series, and takes settings structures and network): who reviews (logins of people who may annotate the project), which cases it covers (every case when left out; a case is the slides sharing a Case pair, and a slide without one is a case of its own), what reviewers should know (protocol) and a due date. With distribute true the cases are handed out among the reviewers straight away, evenly by slide count. Each reviewer then sees their cases on My work. Needs the right to organise.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "name": { "type": "string", "description": "Such as \"PHI review, batch 1\"." },
                    "reviewers": { "type": "array", "items": { "type": "string" }, "description": "Reviewers' logins." },
                    "cases": { "type": "array", "items": { "type": "string" }, "description": "Case names to cover; leave out for every case." },
                    "protocol": { "type": "string", "description": "Guidance shown to reviewers above the decision sheet." },
                    "due": { "type": "string", "description": "Due date, YYYY-MM-DD." },
                    "second_check": { "type": "integer", "minimum": 0, "description": "Second check of signed-off slides by someone else: 0 off (default), 1 every slide, n about one slide in n." },
                    "second_checkers": { "type": "array", "items": { "type": "string" }, "description": "Who does second checks; default the other reviewers." },
                    "distribute": { "type": "boolean", "description": "Hand the cases out among the reviewers now." },
                    "template": { "type": "string", "description": "Template id from list_templates (default phi-review)." },
                    "template_version": { "type": "integer", "minimum": 1, "description": "Template version (default 1)." },
                    "settings": { "type": "object", "description": "Values for the template's settings." },
                    "checked_by": { "type": "object", "properties": { "project": { "type": "string" }, "workflow": { "type": "string" } }, "description": "For mxif-qc: the lab's own check (an mxif-qc-check run that a person has signed) whose settings to use. Only a person can sign one." }
                }),
                &["project", "name"],
            )
        },
        read_only: false,
        to_request: |a| {
            let mut body = json!({ "name": text(a, "name")? });
            for k in [
                "reviewers",
                "cases",
                "protocol",
                "due",
                "distribute",
                "second_check",
                "second_checkers",
                "template",
                "template_version",
                "settings",
                "checked_by",
            ] {
                if !a[k].is_null() {
                    body[k] = a[k].clone();
                }
            }
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/workflows", project(a)?),
                body,
            ))
        },
    },
    Tool {
        name: "workflow_status",
        title: "Workflow progress",
        description: "A project's review workflows with their totals; with workflow, that one in full: every case with its assignee, each slide's stage (check: waiting for automatic steps, which is the PHI check in a PHI review and the template's own steps in any other run, or with problem, why such a step failed; review: a person must answer its decision sheet or step; sent_back; second_look: someone was unsure; second_check; signed_off), each reviewer's share, and grid: the template's steps with each slide's state in each (waiting, ready, running, unsure, sent_back, checking, done, skipped, failed, stale) and counts per step.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "workflow": { "type": "string", "description": "Workflow id, from this tool without it." }
                }),
                &["project"],
            )
        },
        read_only: true,
        to_request: |a| {
            let base = format!("{}/workflows", project(a)?);
            Ok(ApiCall::get(
                match a["workflow"].as_str().filter(|s| !s.is_empty()) {
                    Some(w) => format!("{base}/{}", seg(w)),
                    None => base,
                },
            ))
        },
    },
    Tool {
        name: "assign_cases",
        title: "Assign cases to a reviewer",
        description: "Give cases of a workflow to one person (who must be able to annotate the project), or take them back with assignee null. At most 1000 cases per call. Needs the right to organise.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "workflow": { "type": "string", "description": "Workflow id, from workflow_status." },
                    "cases": { "type": "array", "items": { "type": "string" }, "description": "Case names, as workflow_status lists them." },
                    "assignee": { "type": ["string", "null"], "description": "A login, or null to unassign." }
                }),
                &["project", "workflow", "cases"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!(
                    "{}/workflows/{}/assign",
                    project(a)?,
                    seg(&text(a, "workflow")?)
                ),
                json!({ "cases": a["cases"], "assignee": a["assignee"] }),
            ))
        },
    },
    Tool {
        name: "distribute_cases",
        title: "Hand out unassigned cases",
        description: "Hand every unassigned case of a workflow to its reviewers (or to the reviewers given), evenly by slide count, biggest cases first. Cases already assigned stay with their reviewer. Needs the right to organise.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "workflow": { "type": "string", "description": "Workflow id, from workflow_status." },
                    "reviewers": { "type": "array", "items": { "type": "string" }, "description": "Logins to hand out among, instead of the workflow's reviewers." }
                }),
                &["project", "workflow"],
            )
        },
        read_only: false,
        to_request: |a| {
            let mut body = json!({});
            if !a["reviewers"].is_null() {
                body["reviewers"] = a["reviewers"].clone();
            }
            Ok(ApiCall::with(
                Method::POST,
                format!(
                    "{}/workflows/{}/distribute",
                    project(a)?,
                    seg(&text(a, "workflow")?)
                ),
                body,
            ))
        },
    },
    Tool {
        name: "run_workflow_steps",
        title: "Run a workflow's automatic steps",
        description: "Run a workflow's automatic steps (slide QC's tissue and metrics, the PHI check; for a run over CT series, outlining anatomy and measuring features) on the slides or scans where they are ready, in background jobs; poll them with job_status. Leave step out for every automatic step and slides out for every slide of the run. Person steps are answered with answer_step where the template opens them to agents; sign-offs and reviews (the QC check, the PHI decision sheet) are answered by people in Patina. Needs the right to annotate.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "workflow": { "type": "string", "description": "Workflow id, from workflow_status." },
                    "step": { "type": "string", "description": "One step id, from get_template." },
                    "slides": { "type": "array", "items": { "type": "string" }, "description": "Slide ids; leave out for every slide." }
                }),
                &["project", "workflow"],
            )
        },
        read_only: false,
        to_request: |a| {
            let mut body = json!({});
            for k in ["step", "slides"] {
                if !a[k].is_null() {
                    body[k] = a[k].clone();
                }
            }
            Ok(ApiCall::with(
                Method::POST,
                format!(
                    "{}/workflows/{}/run",
                    project(a)?,
                    seg(&text(a, "workflow")?)
                ),
                body,
            ))
        },
    },
    Tool {
        name: "answer_step",
        title: "Answer a workflow step",
        description: "Answer a workflow step's sheet on one slide, as an agent: only the steps a template opens to agents (sign_off = \"any\" in get_template, such as drawing ROIs, setting gates, debris cut-offs). answers maps item ids (from get_template's sheet items) to values; annotation counts and gated markers are counted from the slide, so draw with save_annotations first. The record says an agent answered. Sign-offs and reviews (the PHI decision sheet, the QC check, a pathologist's sign-out, approving ROIs) are a person's and are refused. Returns the slide's step states. Needs the right to annotate.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "workflow": { "type": "string", "description": "Workflow id, from workflow_status." },
                    "slide": { "type": "string", "description": "Slide id (or a name unique in the project)." },
                    "step": { "type": "string", "description": "Step id, from get_template." },
                    "answers": { "type": "object", "description": "Item id to answer." }
                }),
                &["project", "workflow", "slide", "step", "answers"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!(
                    "{}/workflows/{}/answer",
                    project(a)?,
                    seg(&text(a, "workflow")?)
                ),
                json!({
                    "slide": text(a, "slide")?,
                    "step": text(a, "step")?,
                    "answers": a["answers"].clone(),
                    // Always an agent's answer over MCP.
                    "agent": true,
                }),
            ))
        },
    },
    Tool {
        name: "list_templates",
        title: "Workflow templates",
        description: "The templates a workflow can follow: id, version, name, unit (slide, case or batch), steps, and whether it can run yet (missing lists the commands Patina does not have yet). PHI review and slide QC, plus those a server cannot run by itself yet when it runs with experimental workflows on; each step is marked with its source and, for person steps, sign_off (\"any\" lets an agent answer it with answer_step).",
        schema: || props(json!({}), &[]),
        read_only: true,
        to_request: |_| Ok(ApiCall::get("/api/v1/workflow-templates".to_owned())),
    },
    Tool {
        name: "get_template",
        title: "One workflow template",
        description: "One template in full: each step (kind auto, human, gate or review; command or sheet; who does it; what it needs; where the step comes from, with citations), the run order, problems, and the TOML text.",
        schema: || {
            props(
                json!({
                    "template": { "type": "string", "description": "Template id, optionally with @version, such as slide-qc or phi-review@1." }
                }),
                &["template"],
            )
        },
        read_only: true,
        to_request: |a| {
            Ok(ApiCall::get(format!(
                "/api/v1/workflow-templates/{}",
                seg(&text(a, "template")?)
            )))
        },
    },
    Tool {
        name: "check_template",
        title: "Check a workflow template",
        description: "Check a template written in TOML (the format get_template returns) without saving it: ok is false when it would not load (unknown step ids in needs, a cycle, a bad condition, a human step without a sheet); runnable is false while a step names a command Patina does not have yet.",
        schema: || {
            props(
                json!({
                    "toml": { "type": "string", "description": "The template as TOML." }
                }),
                &["toml"],
            )
        },
        read_only: true,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                "/api/v1/workflow-templates/check".to_owned(),
                json!({ "toml": text(a, "toml")? }),
            ))
        },
    },
    Tool {
        name: "my_work",
        title: "My work",
        description: "The signed-in user's review work across projects: each case assigned to them, with its slides' stages, the next slide to review, and counts (to review, second looks, waiting for automatic steps such as the PHI check, signed off). A slide with problem waits for a person: an automatic step on it failed, and problem says why.",
        schema: || props(json!({}), &[]),
        read_only: true,
        to_request: |_| Ok(ApiCall::get("/api/v1/my-work".to_owned())),
    },
    Tool {
        name: "review_import_candidates",
        title: "Import candidate regions",
        description: "Put regions a detector flagged on queue slides for the reviewer to look at. slides maps a slide id (or a name unique in the queue) to GeoJSON: a FeatureCollection, a Feature or a list of Features. Features without a class become Candidate. Each slide's earlier Candidate boxes are replaced; boxes a reviewer reclassified (to Redact, say) stay, and so do locked ones, which kept_locked counts. Each slide is saved as a new annotation revision; one bad slide does not stop the rest. At most 200 slides per call. Needs the right to annotate.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "slides": {
                        "type": "object",
                        "description": "Slide id or name to its GeoJSON regions.",
                        "additionalProperties": { "type": ["object", "array"] }
                    },
                    "tag": { "type": "string", "description": "The queue's tag (default needs-review)." }
                }),
                &["project", "slides"],
            )
        },
        read_only: false,
        to_request: |a| {
            let slides = a["slides"]
                .as_object()
                .filter(|o| !o.is_empty())
                .ok_or("slides must map slide ids to GeoJSON")?;
            let mut body = json!({ "slides": slides });
            if let Some(t) = a["tag"].as_str() {
                body["tag"] = json!(t);
            }
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/review/candidates", project(a)?),
                body,
            ))
        },
    },
    Tool {
        name: "list_detectors",
        title: "List cell detectors",
        description: "Cell detection models this server can run (StarDist, KongNet, Cellpose-SAM), whether each is ready, and their parameters; and the encoders that start_run can embed slides with, with how those trained here were trained and how they scored. Empty until an administrator downloads models (download_models).",
        schema: empty_schema,
        read_only: true,
        to_request: |_| Ok(ApiCall::get("/api/v1/analysis/detectors".into())),
    },
    Tool {
        name: "list_models",
        title: "List detection models",
        description: "Models on offer from their authors' published weights, with licences, sizes and whether each is installed on this server.",
        schema: empty_schema,
        read_only: true,
        to_request: |_| Ok(ApiCall::get("/api/v1/analysis/models".into())),
    },
    Tool {
        name: "download_models",
        title: "Download detection models",
        description: "Administrators only: download models onto the server from where their authors publish them, checking each file's SHA-256, as a background job (poll job_status). Default every model; KongNet is 2.1 GB and Cellpose-SAM 1.2 GB.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "models": { "type": "array", "items": { "type": "string" }, "description": "Model names from list_models; default all." }
                }
            })
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                "/api/v1/analysis/models/download".into(),
                json!({ "models": strings(a, "models") }),
            ))
        },
    },
    Tool {
        name: "detect_cells",
        title: "Detect cells",
        description: "Start cell detection on the server, in the background, over an area annotation, a rectangle or the whole slide. Detections already inside the region are replaced and the result is stored with the slide. Returns a job; poll job_status until it is done, then read detections_summary. Needs the right to annotate.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "slide": { "type": "string", "description": "Slide id, from list_slides." },
                    "detector": { "type": "string", "description": "Detector id from list_detectors, such as stardist-he for H&E, stardist-fluo for fluorescence, or kongnet-he for H&E when the type of each cell matters: each cell gets a class (Neoplastic, Inflammatory, Connective, Dead or Epithelial) that is the model's guess and that nobody has checked, so say so when you report the numbers." },
                    "annotation": { "type": "string", "description": "Id of an area annotation to analyse." },
                    "rect": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4, "description": "Or a rectangle [x, y, width, height] in level-0 pixels." },
                    "whole_slide": { "type": "boolean", "description": "Or the whole slide (slow on large slides)." },
                    "params": { "type": "object", "description": "Detector parameters from list_detectors, such as channel, prob_threshold, cell_expansion_um or diameter_um." }
                }),
                &["project", "slide", "detector"],
            )
        },
        read_only: false,
        to_request: |a| {
            let mut body = json!({ "kind": "detect", "detector": text(a, "detector")? });
            for k in ["annotation", "rect", "whole_slide", "params"] {
                if !a[k].is_null() {
                    body[k] = a[k].clone();
                }
            }
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/analysis", slide(a)?),
                body,
            ))
        },
    },
    Tool {
        name: "list_findings",
        title: "List findings",
        description: "A project's findings: each with its id, name and marks. A finding is one thing seen in a patient, with a mark on every scan slice or slide that shows it. A scan mark says its scan (study:<Study Instance UID>), series, slice and outline in pixels. A mark with carried is a place a program proposed (carry_finding): a circle to look in, not an outline, and nobody has confirmed it unless checked is true.",
        schema: || {
            props(
                json!({ "project": { "type": "string", "description": "Project id, from list_projects." } }),
                &["project"],
            )
        },
        read_only: true,
        to_request: |a| Ok(ApiCall::get(format!("{}/findings", project(a)?))),
    },
    Tool {
        name: "carry_finding",
        title: "Find a finding on another CT",
        description: "Have a finding that is outlined on a CT looked for on another CT of the same patient, in the background: the two scans are laid on each other and the place is marked with a circle on the other one. Poll job_status, then read list_findings. Refused, with the reason, where the scans can't be laid on each other or the other one doesn't reach that part of the body. The circle says where to look. It does not say that the lesion is still there, nor its size: a person opens the scan, and outlines the lesion, confirms the place or takes it off. Say that nobody has checked it. Needs the right to annotate.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "finding": { "type": "string", "description": "Finding id, from list_findings." },
                    "mark": { "type": "integer", "minimum": 0, "description": "Which of its marks to start from, counted from 0. Left out: its last outline on a CT." },
                    "study": { "type": "string", "description": "Study Instance UID of the CT to look on. Left out: the patient's next CT by study date." },
                    "series": { "type": "string", "description": "Series Instance UID, with its study. Left out: the series most like the one outlined." }
                }),
                &["project", "finding"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!(
                    "{}/findings/{}/carry",
                    project(a)?,
                    seg(&text(a, "finding")?)
                ),
                rest(a, &["project", "finding"]),
            ))
        },
    },
    Tool {
        name: "outline_anatomy",
        title: "Outline anatomy on CT",
        description: "Have a model (TotalSegmentator) outline up to 117 organs, bones, muscles and vessels on CT series of the project's scan archive, in the background: one series, every CT series of a study, or (with neither) of the whole project. Without a series, those outlined before and those under 10 slices are left out. Each series is a job of some minutes: poll job_status, then read anatomy_volumes. The outlines are stored with the scan and replace earlier ones from here. Nobody has checked them: say so whenever you report them. Needs the right to organise.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "study": { "type": "string", "description": "Study Instance UID, from list_anatomy." },
                    "series": { "type": "string", "description": "Series Instance UID, with its study." },
                    "fast": { "type": "boolean", "description": "The coarse network: voxels of 3 mm instead of 1.5 mm, much faster, small structures come out rough." }
                }),
                &["project"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/anatomy", project(a)?),
                rest(a, &["project"]),
            ))
        },
    },
    Tool {
        name: "list_anatomy",
        title: "List CT series and their anatomy",
        description: "The CT series in a project's scan archive: study, series, description, slices, whether anatomy is outlined on them (outline_anatomy), and the job if one is under way.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "study": { "type": "string", "description": "Only this Study Instance UID." }
                }),
                &["project"],
            )
        },
        read_only: true,
        to_request: |a| {
            let mut path = format!("{}/anatomy", project(a)?);
            if a["study"].is_string() {
                path += &format!("?study={}", seg(&text(a, "study")?));
            }
            Ok(ApiCall::get(path))
        },
    },
    Tool {
        name: "anatomy_volumes",
        title: "Volumes of the anatomy on a CT series",
        description: "The structures a model outlined on a CT series (outline_anatomy), each with its group and volume in mL. The volume is a minimum where reaches_end_of_scan is true. Nobody has checked the outlines: say so when you report a volume, and do not call one normal or abnormal.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "study": { "type": "string", "description": "Study Instance UID." },
                    "series": { "type": "string", "description": "Series Instance UID of the CT." }
                }),
                &["project", "study", "series"],
            )
        },
        read_only: true,
        to_request: |a| Ok(ApiCall::get(on_series(a, "anatomy")?)),
    },
    Tool {
        name: "remove_anatomy",
        title: "Remove the anatomy on a CT series",
        description: "Remove the outlines that outline_anatomy made on a CT series. Outlines that came with the study stay. There is no undo: outline it again to have them back.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "study": { "type": "string", "description": "Study Instance UID." },
                    "series": { "type": "string", "description": "Series Instance UID of the CT." }
                }),
                &["project", "study", "series"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall {
                method: Method::DELETE,
                ..ApiCall::get(on_series(a, "anatomy")?)
            })
        },
    },
    Tool {
        name: "measure_features",
        title: "Measure outlined structures on CT",
        description: "Measure structures outlined on CT series of the project's scan archive, in the background: size, shape, attenuation (HU) and texture by the IBSI definitions. Works on any outline stored with the scan (DICOM Segmentation or RT Structure Set), drawn by a person or by outline_anatomy: one series, every series of a study, or (with neither) of the whole project, leaving out those without the structure. Poll job_status, then read scan_features. The numbers also go into the project's patient data, one table for each structure. For research: do not call a value normal or abnormal, and say when nobody has checked the outline. Needs the right to organise.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "structures": { "type": "array", "items": { "type": "string" }, "description": "1 to 20 structures, by the names the outlines give them (scan_features lists them), such as Liver." },
                    "study": { "type": "string", "description": "Study Instance UID, from list_anatomy." },
                    "series": { "type": "string", "description": "Series Instance UID, with its study." },
                    "outlines": { "type": "string", "description": "Where a structure is in several files: a file's SOP Instance UID from scan_features, or patina for those outline_anatomy made." },
                    "settings": { "type": "string", "enum": ["ct", "lung-ct"], "description": "ct (the default) for any structure; lung-ct adds the filters of a published lung tumour study, slower." }
                }),
                &["project", "structures"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/features", project(a)?),
                rest(a, &["project"]),
            ))
        },
    },
    Tool {
        name: "scan_features",
        title: "Features measured on a CT series",
        description: "What measure_features measured on a CT series, by structure and with units, who or what drew each outline and whether a person checked it; and the outlines on the series with the structures that can be measured.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "study": { "type": "string", "description": "Study Instance UID." },
                    "series": { "type": "string", "description": "Series Instance UID of the CT." }
                }),
                &["project", "study", "series"],
            )
        },
        read_only: true,
        to_request: |a| Ok(ApiCall::get(on_series(a, "features")?)),
    },
    Tool {
        name: "measure_cells",
        title: "Measure cell compartments",
        description: "Start measuring every channel's intensity in each detected cell's nucleus, cytoplasm, membrane and whole cell, on the server in the background (multiplex). Columns are named like 'Membrane: CD3 mean' and stored with the detections; gating is re-applied. Returns a job; poll job_status. Needs the right to annotate.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "slide": { "type": "string" },
                    "compartments": { "type": "array", "items": { "type": "string", "enum": ["nucleus", "cytoplasm", "membrane", "cell"] }, "description": "Default all four." },
                    "stats": { "type": "array", "items": { "type": "string", "enum": ["mean", "median", "std", "min", "max", "total"] }, "description": "Default mean." },
                    "channels": { "type": "array", "items": { "type": ["integer", "string"] }, "description": "Channel indices or names; default all." },
                    "pixel_size_um": { "type": "number", "description": "Measure at this pixel size; default full resolution." },
                    "membrane_um": { "type": "number", "description": "Membrane thickness in µm (default 1)." }
                }),
                &["project", "slide"],
            )
        },
        read_only: false,
        to_request: |a| {
            let mut params = json!({});
            for k in [
                "compartments",
                "stats",
                "channels",
                "pixel_size_um",
                "membrane_um",
            ] {
                if !a[k].is_null() {
                    params[k] = a[k].clone();
                }
            }
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/analysis", slide(a)?),
                json!({ "kind": "measure", "params": params }),
            ))
        },
    },
    Tool {
        name: "start_run",
        title: "Run a step on many slides",
        description: "Run one step on many slides of a project in the background: cell detection over whole slides (detect), measuring cells (measure), slide QC (slide_qc), the PHI check (phi_check) or describing the tissue in numbers for later models (embed; the numbers stay in a file next to the slide). Each slide is worked on near its data, by a worker or cluster where there is one. Slides that have this step's result with the same settings are left out unless again is true. Returns the run's id, its jobs, and the slides left out; poll run_status. Needs the right to annotate.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "step": { "type": "string", "enum": crate::steps::KINDS },
                    "slides": { "type": "array", "items": { "type": "string" }, "description": "Slide ids; every slide of the project when left out." },
                    "detector": { "type": "string", "description": "For detect: detector id from list_detectors. For embed: the encoder, such as uni2-h or conch-v1.5 where installed, dinov2-small when left out." },
                    "params": { "type": "object", "description": "The step's settings: the detector's, those of measure_cells, min_part_mm2 for slide_qc (on multiplex slides faults, strictness, markers, nuclear and autofluorescence, as the settings of the template mxif-qc), or pixel_size_um and min_tissue for embed." },
                    "again": { "type": "boolean", "description": "Also do slides already done with these settings." }
                }),
                &["project", "step"],
            )
        },
        read_only: false,
        to_request: |a| {
            let mut body = json!({ "step": text(a, "step")? });
            for k in ["slides", "detector", "params", "again"] {
                if !a[k].is_null() {
                    body[k] = a[k].clone();
                }
            }
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/runs", project(a)?),
                body,
            ))
        },
    },
    Tool {
        name: "run_status",
        title: "Run status",
        description: "How a run over many slides (start_run) is getting on: slides done of all, each slide's error, and its jobs with where each runs and why.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "run": { "type": "string", "description": "Run id, from start_run." }
                }),
                &["project", "run"],
            )
        },
        read_only: true,
        to_request: |a| {
            Ok(ApiCall::get(format!(
                "{}/runs/{}",
                project(a)?,
                seg(&text(a, "run")?)
            )))
        },
    },
    Tool {
        name: "cancel_run",
        title: "Cancel a run",
        description: "Stop what is left of a run over many slides. Slides already done keep their results.",
        schema: || {
            props(
                json!({ "project": { "type": "string" }, "run": { "type": "string" } }),
                &["project", "run"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/runs/{}/cancel", project(a)?, seg(&text(a, "run")?)),
                json!({}),
            ))
        },
    },
    Tool {
        name: "job_status",
        title: "Job status",
        description: "Progress of a background job (detect_cells, measure_cells, phi_check, catalog_load, download_models): state queued, running, cancelling, done, failed or cancelled; work done of total; seconds; result or error.",
        schema: || {
            props(
                json!({ "job": { "type": "string", "description": "Job id, as the call that started it returned." } }),
                &["job"],
            )
        },
        read_only: true,
        to_request: |a| {
            Ok(ApiCall::get(format!(
                "/api/v1/jobs/{}",
                seg(&text(a, "job")?)
            )))
        },
    },
    Tool {
        name: "list_jobs",
        title: "List jobs",
        description: "The user's background jobs, newest first (administrators see everyone's); optionally only one project's or slide's, or only those still running.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string" },
                    "slide": { "type": "string" },
                    "active": { "type": "boolean", "description": "Only queued and running jobs." }
                }
            })
        },
        read_only: true,
        to_request: |a| {
            let mut q = Vec::new();
            for k in ["project", "slide"] {
                if let Some(v) = a[k].as_str() {
                    q.push(format!("{k}={}", seg(v)));
                }
            }
            if a["active"].as_bool() == Some(true) {
                q.push("active=true".into());
            }
            Ok(ApiCall::get(format!("/api/v1/jobs?{}", q.join("&"))))
        },
    },
    Tool {
        name: "cancel_job",
        title: "Cancel a job",
        description: "Stop a queued or running job; stored detections stay as they were.",
        schema: || props(json!({ "job": { "type": "string" } }), &["job"]),
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("/api/v1/jobs/{}/cancel", seg(&text(a, "job")?)),
                json!({}),
            ))
        },
    },
    Tool {
        name: "detections_summary",
        title: "Detection summary",
        description: "A slide's stored detections: count, cells, classes, per-measurement mean, std, min and max, the runs that made them, and the gating.",
        schema: ps_schema,
        read_only: true,
        to_request: |a| Ok(ApiCall::get(format!("{}/detections/summary", slide(a)?))),
    },
    Tool {
        name: "list_figures",
        title: "List figures",
        description: "The project's multipanel figures: id, name, owner, revision and number of panels.",
        schema: p_schema,
        read_only: true,
        to_request: |a| Ok(ApiCall::get(format!("{}/figures", project(a)?))),
    },
    Tool {
        name: "create_figure",
        title: "Start a figure",
        description: "Start a multipanel figure in a project, at a journal's page width. Then add_figure_panel for each slide region, insets with inset_of, and preview_figure to look at it. Returns the figure.",
        schema: || {
            let mut m = page_props();
            m.insert(
                "project".into(),
                json!({ "type": "string", "description": "Project id, from list_projects." }),
            );
            props(Value::Object(m), &["project"])
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/figures", project(a)?),
                rest(a, &["project"]),
            ))
        },
    },
    Tool {
        name: "get_figure",
        title: "Read a figure",
        description: "A figure: each panel with its letter, slide, region and place on the page, the issues found against figure guidance (missing scale bars or captions, enlarged panels, red-green channel pairs, text too small), a draft legend and methods text, and the revision to pass back.",
        schema: || with_props(figure_ref_props(), json!({}), &["project", "figure"]),
        read_only: true,
        to_request: |a| Ok(ApiCall::get(figure(a)?)),
    },
    Tool {
        name: "set_figure",
        title: "Figure page settings",
        description: "Change a figure's name, page width (preset or width_mm), panels per row, gutter, export dpi, text sizes or letter style.",
        schema: || {
            with_props(
                figure_ref_props(),
                Value::Object(page_props()),
                &["project", "figure"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::PATCH,
                figure(a)?,
                rest(a, &["project", "figure"]),
            ))
        },
    },
    Tool {
        name: "add_figure_panel",
        title: "Add a figure panel",
        description: "Add a panel: a region of a project slide (the whole slide when region is left out), shown with the slide's saved display settings; or, with inset_of, a magnified inset of part of a panel, which draws a box on that panel. Every panel gets a scale bar from the slide's pixel size. Pick regions with slide_info and get_tile.",
        schema: || {
            with_props(
                figure_ref_props(),
                json!({
                    "slide": { "type": "string", "description": "Slide id, from list_slides. Not used for an inset." },
                    "inset_of": { "type": "string", "description": "Make an inset of this panel (letter or id); region is then required and must lie inside it." },
                    "region": { "type": "array", "items": { "type": "number" }, "description": "[x, y, width, height] in level-0 slide pixels." },
                    "caption": { "type": "string", "description": "What the panel shows, for the legend." },
                    "group": { "type": "string" },
                    "channels": { "type": "array", "items": { "type": ["string", "integer"] }, "description": "Multichannel slides: the channels to show, by name or index; the saved ones when left out." },
                    "color": { "type": "string", "description": "Inset frame colour (default yellow on brightfield)." }
                }),
                &["project", "figure"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::POST,
                format!("{}/panels", figure(a)?),
                rest(a, &["project", "figure"]),
            ))
        },
    },
    Tool {
        name: "update_figure_panel",
        title: "Change a figure panel",
        description: "Change a panel's caption, scale bar, inset colour, region or channels, move it (to or by), or add a mark (arrow, box or text) or clear its marks.",
        schema: || {
            with_props(
                figure_ref_props(),
                panel_props(),
                &["project", "figure", "panel"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::with(
                Method::PATCH,
                format!("{}/panels/{}", figure(a)?, seg(&text(a, "panel")?)),
                rest(a, &["project", "figure", "panel"]),
            ))
        },
    },
    Tool {
        name: "remove_figure_panel",
        title: "Remove a figure panel",
        description: "Remove a panel; its insets become plain panels.",
        schema: || {
            with_props(
                figure_ref_props(),
                json!({ "panel": { "type": "string", "description": "Panel letter or id." } }),
                &["project", "figure", "panel"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall {
                method: Method::DELETE,
                ..ApiCall::get(format!("{}/panels/{}", figure(a)?, seg(&text(a, "panel")?)))
            })
        },
    },
    Tool {
        name: "preview_figure",
        title: "Look at a figure",
        description: "The figure as a small PNG (96 dpi unless dpi is given, at most 150), optionally as seen with a colour-vision deficiency (simulate: protanopia, deuteranopia, tritanopia, greyscale).",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "figure": { "type": "string" },
                    "dpi": { "type": "number", "minimum": 20, "maximum": 150 },
                    "simulate": { "type": "string", "enum": ["protanopia", "deuteranopia", "tritanopia", "greyscale"] }
                }),
                &["project", "figure"],
            )
        },
        read_only: true,
        to_request: |a| {
            let q = render_query(a, &["dpi", "simulate"]);
            Ok(ApiCall {
                image: true,
                ..ApiCall::get(format!("{}/preview?{q}", figure(a)?))
            })
        },
    },
    Tool {
        name: "export_figure",
        title: "Export a figure",
        description: "Render the figure at print resolution (the figure's dpi unless given) as PNG, TIFF or SVG. Returns the issues found after rendering, the legend, the methods text (regions, pixel sizes, display settings), the file's size and a download link (signed-in GET; send the same Authorization header). Print-resolution files are megabytes, so the file itself comes back only with inline: true, and only up to 5 MB; use preview_figure to look at it.",
        schema: || {
            props(
                json!({
                    "project": { "type": "string" },
                    "figure": { "type": "string" },
                    "format": { "type": "string", "enum": ["png", "tiff", "svg"] },
                    "dpi": { "type": "number", "minimum": 72, "maximum": 1200 },
                    "simulate": { "type": "string", "enum": ["protanopia", "deuteranopia", "tritanopia", "greyscale"] },
                    "inline": { "type": "boolean", "description": "Also return the file itself (at most 5 MB). Default false: a download link only." }
                }),
                &["project", "figure"],
            )
        },
        read_only: true,
        to_request: |a| {
            let q = render_query(a, &["format", "dpi", "simulate"]);
            let link = Some(format!("{}/export?{q}", figure(a)?));
            if a["inline"].as_bool() == Some(true) {
                return Ok(ApiCall {
                    file: true,
                    link,
                    ..ApiCall::get(format!("{}/export?embed=true&{q}", figure(a)?))
                });
            }
            // Rendered to measure it, but only the record comes back.
            let mut q2 = render_query(a, &["dpi", "simulate"]);
            q2.push_str(&format!(
                "&format=json&size_of={}",
                a["format"].as_str().unwrap_or("png")
            ));
            Ok(ApiCall {
                link,
                ..ApiCall::get(format!("{}/export?{q2}", figure(a)?))
            })
        },
    },
    Tool {
        name: "delete_figure",
        title: "Delete a figure",
        description: "Delete a figure (its definition is kept in the audit log). Deleting someone else's figure needs the right to edit others' annotations.",
        schema: || with_props(figure_ref_props(), json!({}), &["project", "figure"]),
        read_only: false,
        to_request: |a| {
            Ok(ApiCall {
                method: Method::DELETE,
                ..ApiCall::get(figure(a)?)
            })
        },
    },
    Tool {
        name: "audit_log",
        title: "Audit log",
        description: "Recent entries of the audit log, newest first, for one project (needs its owner, a group owner or an administrator) or, for administrators, the whole server.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
                }
            })
        },
        read_only: true,
        to_request: |a| {
            let mut q = vec![format!(
                "limit={}",
                a["limit"].as_u64().unwrap_or(50).min(500)
            )];
            if let Some(p) = a["project"].as_str() {
                q.push(format!("project={}", seg(p)));
            }
            Ok(ApiCall::get(format!("/api/v1/audit?{}", q.join("&"))))
        },
    },
    Tool {
        name: "list_viewers",
        title: "List viewers",
        description: "Your open Patina windows and browser tabs that agents may drive: id, name, kind (desktop or web) and what is open. Use viewer_tools for what one offers and viewer_call to drive it.",
        schema: empty_schema,
        read_only: true,
        to_request: |_| Ok(ApiCall::get("/api/v1/viewers".into())),
    },
    Tool {
        name: "start_viewer",
        title: "Open Patina",
        description: "Open a Patina window on this computer when none of yours is connected, and wait (up to wait_secs, default 30) for it to join; returns the viewer. viewer_call and open_in_viewer do this on their own when no window is open. Only the desktop app's own server (`patina serve`) can do this.",
        schema: || {
            json!({
                "type": "object",
                "properties": { "wait_secs": { "type": "integer", "description": "Seconds to wait for the window, 1 to 60." } }
            })
        },
        read_only: false,
        to_request: |a| {
            let mut body = json!({});
            if let Some(w) = a["wait_secs"].as_u64() {
                body["wait_secs"] = json!(w);
            }
            Ok(ApiCall::with(
                Method::POST,
                "/api/v1/viewers/start".into(),
                body,
            ))
        },
    },
    Tool {
        name: "viewer_tools",
        title: "Viewer tools",
        description: "The tools one viewer offers (navigation, screenshots, annotations, channels, figures and more), with their argument schemas, for viewer_call.",
        schema: || viewer_schema(json!({}), &[]),
        read_only: true,
        to_request: |a| {
            let v = a["viewer"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("-");
            Ok(ApiCall::get(format!("/api/v1/viewers/{}", seg(v))))
        },
    },
    Tool {
        name: "viewer_call",
        title: "Drive a viewer",
        description: "Run one of a viewer's tools (see viewer_tools), such as view_set, objects_add or figure commands, in your open window. It runs as an agent's change: the person sees it, can undo it, and it is in the action log.",
        schema: || {
            viewer_schema(
                json!({
                    "tool": { "type": "string", "description": "The viewer tool's name, such as view_set." },
                    "arguments": { "type": "object", "description": "The tool's arguments." }
                }),
                &["tool"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::relay(
                "/api/v1/viewers/call",
                json!({ "viewer": viewer_arg(a), "tool": text(a, "tool")?, "arguments": a.get("arguments").cloned().unwrap_or(json!({})) }),
            ))
        },
    },
    Tool {
        name: "viewer_screenshot",
        title: "Viewer screenshot",
        description: "See your open window's slide canvas as an image, with annotations drawn, once its tiles have loaded. With region [x, y, width, height] (level-0 slide pixels, as in the figure tools) it shows that region and puts the view back. With window: true it shows the whole app window as the person sees it (bars, panels, open menus, dialogs), on any screen, with no slide needed; identifying details on the PHI decision sheet and label and macro images are masked, and the system's own menu bar and file pickers are not in it.",
        schema: || {
            viewer_schema(
                json!({
                    "region": region_xywh(),
                    "window": {"type": "boolean", "description": "The whole app window, not only the slide (default false). Not with region."},
                    "max_size": {"type": "integer", "description": "Longest edge in pixels (default 1024, or 1568 with window)."}
                }),
                &[],
            )
        },
        read_only: true,
        to_request: |a| {
            let mut args = json!({});
            if let Some(v) = a.get("max_size") {
                args["max_size"] = v.clone();
            }
            if let Some(v) = a.get("window") {
                args["window"] = v.clone();
            }
            if let Some(r) = corners(a)? {
                args["region"] = r;
            }
            Ok(ApiCall::relay(
                "/api/v1/viewers/call",
                json!({ "viewer": viewer_arg(a), "tool": "screenshot", "arguments": args }),
            ))
        },
    },
    Tool {
        name: "open_in_viewer",
        title: "Open in viewer",
        description: "Open one of this server's slides (project and slide ids from list_projects and list_slides) in your open window, showing region [x, y, width, height] if given (level-0 slide pixels, as in the figure tools), so the person sees what you found.",
        schema: || {
            viewer_schema(
                json!({
                    "project": { "type": "string", "description": "Project id, from list_projects." },
                    "slide": { "type": "string", "description": "Slide id, from list_slides." },
                    "region": region_xywh()
                }),
                &["project", "slide"],
            )
        },
        read_only: false,
        to_request: |a| {
            Ok(ApiCall::relay(
                "/api/v1/viewers/open",
                json!({ "viewer": viewer_arg(a), "project": text(a, "project")?, "slide": text(a, "slide")?, "region": corners(a)? }),
            ))
        },
    },
];

/// Largest file a tool returns inline.
const INLINE_MAX_BYTES: usize = 5 << 20;

/// A region as every server tool takes it (N53): `[x, y, width, height]`.
fn region_xywh() -> Value {
    json!({"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4,
           "description": "[x, y, width, height] in level-0 slide pixels."})
}

/// `region` (`[x, y, width, height]`) as the window's `[x0, y0, x1, y1]`.
fn corners(a: &Value) -> Result<Option<Value>, String> {
    let Some(r) = a.get("region").filter(|r| !r.is_null()) else {
        return Ok(None);
    };
    let v: Vec<f64> = r
        .as_array()
        .map(|v| v.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default();
    let [x, y, w, h] = v[..] else {
        return Err("region must be [x, y, width, height]".into());
    };
    if w <= 0.0 || h <= 0.0 {
        return Err(format!(
            "region is [x, y, width, height]; width {w} and height {h} must be above 0"
        ));
    }
    Ok(Some(json!([x, y, x + w, y + h])))
}

/// The tool list for `tools/list`.
pub fn tool_list() -> Vec<Value> {
    TOOLS
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "title": t.title,
                "description": t.description,
                "inputSchema": schema_of(t),
                "annotations": {
                    "readOnlyHint": t.read_only,
                    "destructiveHint": t.name.starts_with("delete_"),
                    "openWorldHint": false,
                },
            })
        })
        .collect()
}

/// Refuse requests from another site's page (DNS rebinding and the like):
/// a browser always sends `Origin`, and it must be this server.
fn origin_ok(parts: &axum::http::request::Parts) -> bool {
    let Some(origin) = parts.headers.get(header::ORIGIN) else {
        return true;
    };
    let host = parts
        .headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    origin
        .to_str()
        .ok()
        .and_then(|o| o.split_once("://").map(|(_, rest)| rest))
        .is_some_and(|o| o == host)
}

async fn handle(State(m): State<Arc<McpState>>, req: Request) -> Response {
    let (mut parts, body) = req.into_parts();
    if !origin_ok(&parts) {
        return (
            StatusCode::FORBIDDEN,
            "cross-origin MCP requests are refused",
        )
            .into_response();
    }
    let caller = match Caller::from_request_parts(&mut parts, &m.server).await {
        Ok(c) => c,
        Err(e) => {
            let mut r = e.into_response();
            r.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                header::HeaderValue::from_static("Bearer realm=\"patina\""),
            );
            return r;
        }
    };
    if let Some(r) = crate::agents::mcp_refusal(&m.server, &caller.token_hash).await {
        return r;
    }
    let Ok(bytes) = axum::body::to_bytes(body, 256 << 20).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, "request too large").into_response();
    };
    let msg: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            return axum::Json(json!({
                "jsonrpc": "2.0", "id": null,
                "error": { "code": -32700, "message": format!("parse error: {e}") }
            }))
            .into_response();
        }
    };
    let mut creds = Credentials::from(&parts);
    creds.origin = crate::home::origin(&m.server, &parts.headers);
    let answer = match msg {
        Value::Array(batch) => {
            let mut out = Vec::new();
            for m1 in &batch {
                if let Some(a) = one(&m, &creds, &caller, m1).await {
                    out.push(a);
                }
            }
            (!out.is_empty()).then_some(Value::Array(out))
        }
        msg => one(&m, &creds, &caller, &msg).await,
    };
    match answer {
        Some(a) => axum::Json(a).into_response(),
        // Notifications and responses only.
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// The caller's credentials, copied onto each replayed API request.
struct Credentials {
    authorization: Option<header::HeaderValue>,
    cookie: Option<header::HeaderValue>,
    /// The agent's own program and address, for the access log.
    user_agent: Option<header::HeaderValue>,
    peer: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>,
    /// This server as the caller reached it, for download links.
    origin: String,
}

impl From<&axum::http::request::Parts> for Credentials {
    fn from(p: &axum::http::request::Parts) -> Self {
        Self {
            authorization: p.headers.get(header::AUTHORIZATION).cloned(),
            cookie: p.headers.get(header::COOKIE).cloned(),
            user_agent: p.headers.get(header::USER_AGENT).cloned(),
            peer: p.extensions.get().copied(),
            origin: String::new(),
        }
    }
}

async fn one(m: &McpState, creds: &Credentials, caller: &Caller, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned()?;
    msg.get("method")?;
    let method = msg["method"].as_str().unwrap_or("");
    let params = &msg["params"];
    let result: Result<Value, (i64, String)> = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or(VERSIONS[0]);
            let version = VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": {
                    "name": "patina-server",
                    "title": format!("Patina server ({})", m.server.config().name),
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_list() })),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            let args = if params["arguments"].is_null() {
                json!({})
            } else {
                params["arguments"].clone()
            };
            Ok(call_tool(m, creds, caller, name, &args).await)
        }
        "resources/list" => Ok(json!({ "resources": [] })),
        "prompts/list" => Ok(json!({ "prompts": [] })),
        _ => Err((-32601, format!("method not found: {method}"))),
    };
    Some(match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    })
}

fn tool_error(msg: impl Into<String>) -> Value {
    json!({ "content": [{ "type": "text", "text": msg.into() }], "isError": true })
}

async fn call_tool(
    m: &McpState,
    creds: &Credentials,
    caller: &Caller,
    name: &str,
    args: &Value,
) -> Value {
    let Some(tool) = TOOLS.iter().find(|t| t.name == name) else {
        return tool_error(format!("unknown tool {name}"));
    };
    // A mistyped or unknown argument is an error, not ignored (N47).
    if let Err(e) = patina_core::args::check(&schema_of(tool), args) {
        return tool_error(e);
    }
    let call = match (tool.to_request)(args) {
        Ok(c) => c,
        Err(e) => return tool_error(e),
    };
    log::info!("mcp: {} calls {name}", caller.user.login);
    let mut req = axum::http::Request::builder()
        .method(call.method)
        .uri(&call.path)
        // The outer request passed the CSRF check already.
        .header(CSRF_HEADER, "1")
        .header(crate::server::AGENT_HEADER, "1")
        .extension(crate::agents::ViaMcp);
    if let Some(a) = &creds.authorization {
        req = req.header(header::AUTHORIZATION, a);
    }
    if let Some(c) = &creds.cookie {
        req = req.header(header::COOKIE, c);
    }
    if let Some(u) = &creds.user_agent {
        req = req.header(header::USER_AGENT, u);
    }
    if let Some(p) = creds.peer {
        req = req.extension(p);
    }
    let req = match call.body {
        Some(b) => req
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    };
    let Ok(req) = req else {
        return tool_error("bad request");
    };
    let resp = match m.api.clone().oneshot(req).await {
        Ok(r) => r,
        Err(e) => return tool_error(format!("{e}")),
    };
    let status = resp.status();
    let ctype = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let Ok(bytes) = axum::body::to_bytes(resp.into_body(), 1 << 30).await else {
        return tool_error("could not read the reply");
    };
    if !status.is_success() {
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let msg = v["message"].as_str().map_or_else(
            || String::from_utf8_lossy(&bytes).into_owned(),
            str::to_owned,
        );
        // The API says only what is missing ("slide 9"): the status said why.
        let msg = if status == StatusCode::NOT_FOUND
            && !msg.starts_with("no ")
            && !msg.contains("not ")
        {
            format!("not found: {msg}")
        } else {
            msg
        };
        let mut out = tool_error(msg);
        if status == StatusCode::CONFLICT && !call.passthrough {
            out["structuredContent"] = v;
        }
        return out;
    }
    if call.passthrough {
        return serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| tool_error("the viewer sent a result that is not JSON"));
    }
    if call.image {
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        return json!({ "content": [{ "type": "image", "data": data, "mimeType": ctype }] });
    }
    if bytes.is_empty() {
        return json!({ "content": [{ "type": "text", "text": "done" }] });
    }
    let mut v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if let (Some(link), Some(o)) = (&call.link, v.as_object_mut()) {
        o.insert("download".into(), format!("{}{link}", creds.origin).into());
    }
    // Print files are big; a reply of tens of megabytes swamps an agent.
    if call.file
        && v["file_base64"]
            .as_str()
            .is_some_and(|d| d.len() > INLINE_MAX_BYTES / 3 * 4)
        && let Some(o) = v.as_object_mut()
    {
        o.remove("file_base64");
        o.insert(
            "note".into(),
            format!(
                "the file is over {} MB, so it is not returned inline; download it from `download`",
                INLINE_MAX_BYTES >> 20
            )
            .into(),
        );
    }
    if call.file
        && let Some(data) = v
            .as_object_mut()
            .and_then(|o| o.remove("file_base64"))
            .and_then(|d| d.as_str().map(str::to_owned))
    {
        let mime = v["mime"].as_str().unwrap_or("application/octet-stream");
        let file = if mime == "image/png" || mime == "image/jpeg" {
            json!({ "type": "image", "data": data, "mimeType": mime })
        } else {
            let name = v["file"].as_str().unwrap_or("figure");
            json!({ "type": "resource", "resource": {
                "uri": format!("patina-figure:///{}", seg(name)),
                "mimeType": mime,
                "blob": data,
            } })
        };
        return json!({
            "content": [{ "type": "text", "text": v.to_string() }, file],
            "structuredContent": v,
        });
    }
    match name {
        // The agent has its own note; list_notes has everyone's.
        "start_notes" | "post_note" | "update_note" | "end_notes" => {
            v = json!({ "applied": v["applied"], "rev": v["notes"]["rev"] });
        }
        // One decision, not the whole queue again.
        "review_decide" => {
            if let Some(o) = v.as_object_mut() {
                o.remove("slides");
            }
        }
        _ => {}
    }
    let page = PAGED
        .iter()
        .find(|p| p.tool == name)
        .and_then(|p| cut_to_page(p, args, &mut v));
    let mut content = vec![];
    if let Some(page) = page {
        match v.as_object_mut() {
            Some(o) => {
                o.insert("page".into(), page);
            }
            None => {
                content.push(json!({ "type": "text", "text": json!({ "page": page }).to_string() }))
            }
        }
    }
    content.insert(0, json!({ "type": "text", "text": v.to_string() }));
    let mut out = json!({ "content": content });
    if v.is_object() {
        out["structuredContent"] = v;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_have_valid_names_and_schemas() {
        for t in tool_list() {
            let n = t["name"].as_str().unwrap();
            assert!(n.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "{n}");
            assert_eq!(t["inputSchema"]["type"], "object", "{n}");
        }
    }

    #[test]
    fn long_lists_come_in_pages() {
        let p = Paged {
            tool: "t",
            lists: &["/a", "/b/c"],
            rows: 2,
        };
        let whole = json!({ "a": [1, 2, 3, 4, 5], "b": { "c": [6, 7, 8, 9, 0] } });
        let cut = |args: Value| {
            let mut v = whole.clone();
            let page = cut_to_page(&p, &args, &mut v);
            (v, page.unwrap_or_default())
        };
        let (v, page) = cut(json!({}));
        assert_eq!(v, json!({ "a": [1, 2], "b": { "c": [6, 7] } }));
        assert_eq!(
            page,
            json!({ "total": 5, "offset": 0, "returned": 2, "next_offset": 2 })
        );
        let (v, page) = cut(json!({ "offset": 4 }));
        assert_eq!(v, json!({ "a": [5], "b": { "c": [0] } }));
        assert_eq!(page["next_offset"], Value::Null);
        // Everything fits: the reply is as it was.
        assert_eq!(cut(json!({ "limit": 5 })), (whole.clone(), Value::Null));
        // Past the end.
        let (v, page) = cut(json!({ "offset": 9 }));
        assert_eq!(v["a"], json!([]));
        assert_eq!(page["total"], 5);
        // Every paged tool exists.
        for p in PAGED {
            assert!(TOOLS.iter().any(|t| t.name == p.tool), "{}", p.tool);
        }
    }

    #[test]
    fn arguments_are_encoded_into_paths() {
        let t = TOOLS.iter().find(|t| t.name == "get_tile").unwrap();
        let c = (t.to_request)(
            &json!({"project": "a/b", "slide": "s 1", "level": 2, "col": 0, "row": 1}),
        )
        .unwrap();
        assert_eq!(c.path, "/api/v1/projects/a%2Fb/slides/s%201/tiles/2/0/1");
        assert!(c.image);
        assert!((t.to_request)(&json!({"project": "p"})).is_err());
    }
}
