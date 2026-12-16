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
poll job_status, then read detections_summary. To set up a study: create_project, find the files \
with list_server_files, then register_slides with each slide's case, a dataset and tags (the tag \
needs-review queues slides for review). Registered slides are checked for PHI in a \
background job (phi_check runs it again); phi_status shows each slide's PHI status and set_phi can \
flag slides but never clear them. To work through a review queue: review_start, then for each slide \
in review_status look at it with get_tile (and its Candidate boxes with get_annotations), record \
review_decide, and add Redact annotations with save_annotations where writing must be redacted; \
review_import_candidates adds a detector's regions and review_export returns the decisions as CSV \
and the Redact regions as GeoJSON. review_sheet shows what a person must answer on a slide before \
signing it off; only a person signs off. To hand review out to people: create_workflow with \
reviewers (distribute true shares the cases out), assign_cases to move cases, workflow_status for \
progress (its grid gives each slide's state in every step); each reviewer sees their cases on My \
work (my_work). A workflow follows a template (list_templates, get_template; check_template checks \
TOML for a new one); only templates whose steps all exist can run. run_workflow_steps runs a \
workflow's automatic steps (slide QC, the PHI check) where they are ready; answer_step answers \
the person steps a template opens to agents (sign_off = \"any\"), never sign-offs or reviews. Public datasets: \
catalog_search, catalog_describe and catalog_slides find them; catalog_plan shows what a load \
would do and catalog_load loads slides (streamed, never copied) and their annotation layers into \
a project as a job. This is patina-server (data, no viewer); patina-desktop \
(`patina --mcp`) drives a viewer window instead and has different tools.";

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
}

impl ApiCall {
    fn get(path: String) -> Self {
        Self {
            method: Method::GET,
            path,
            body: None,
            image: false,
        }
    }

    fn with(method: Method, path: String, body: Value) -> Self {
        Self {
            method,
            path,
            body: Some(body),
            image: false,
        }
    }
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
            "layers": { "type": "array", "items": { "type": "string" }, "description": "Layer ids; every layer when left out, none when []." },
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
        description: "One tile of a slide's pyramid as an image. Level 0 is full resolution; slide_info gives each level's tile grid. The coarsest level shows the whole slide in a few tiles.",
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
        description: "Replace a slide's annotations with a GeoJSON FeatureCollection. base_revision is the revision you read; if the server has a newer one the save is refused as a conflict. New features are stamped with your user as author; changing or deleting another user's feature needs that right in the project's group.",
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
        title: "Register slides",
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
        name: "catalog_search",
        title: "Search the data catalog",
        description: "Search the public datasets this server can load (slides streamed from where they are published, never copied): words, plus facet:value terms (loads, has, organ, stain, modality, licence, source, state; has:annotations finds datasets with annotation layers). Returns each dataset's summary and the facet counts. Then catalog_describe, catalog_slides, catalog_plan and catalog_load.",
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
        description: "Load a catalog dataset's slides (all, or those named or matching where/filter) into a project, streamed from where they are published, each with its case, a dataset per catalog label and the catalog's key-values; then put the dataset's annotation layers on them (all unless layers names some; [] for none): outlines become annotations, cell segmentations become detections. Public data is not checked for PHI unless phi_check is true; its slides are marked public_source. Any size may be loaded. Returns a job; poll job_status, cancel_job stops it between slides. Needs the right to organise and annotate.",
        schema: catalog_load_schema,
        read_only: false,
        to_request: |a| catalog_call(a, "load"),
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
        description: "Record a decision on one queue slide: pen-mark (marker ink only, nothing to redact), text (writing that must be redacted; add Redact annotations over it with save_annotations), clear (nothing written) or unsure (needs a second look), with an optional note. Kept as the slide's review.* key-values with who and when; deciding again replaces it. Returns the queue with the next undecided slide. Needs the right to annotate.",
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
        description: "One slide's PHI decision sheet: every finding of its PHI check as a numbered item (metadata fields, label, macro, marks on the slide), each with a plain-language reason, the masked value, the answers it takes and the answer a reviewer gave; plus the outcome so far (answered, unsure, whether the slide contains PHI and what a de-identified copy would remove) and any sign-off. Read only: answering and signing off are for a person in the viewer.",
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
        name: "create_workflow",
        title: "Set up a workflow",
        description: "Set up a workflow on a project (a PHI review unless template names another runnable template from list_templates): who reviews (logins of people who may annotate the project), which cases it covers (every case when left out; a case is the slides sharing a Case pair, and a slide without one is a case of its own), what reviewers should know (protocol) and a due date. With distribute true the cases are handed out among the reviewers straight away, evenly by slide count. Each reviewer then sees their cases on My work. Needs the right to organise.",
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
                    "settings": { "type": "object", "description": "Values for the template's settings." }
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
        description: "A project's review workflows with their totals; with workflow, that one in full: every case with its assignee, each slide's stage (check: waiting for the PHI check; review: a person must answer its decision sheet; second_look: someone was unsure; signed_off), each reviewer's share, and grid: the template's steps with each slide's state in each (waiting, ready, running, unsure, sent_back, checking, done, skipped, failed, stale) and counts per step.",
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
        description: "Run a workflow's automatic steps (slide QC's tissue and metrics, the PHI check) on the slides where they are ready, in background jobs; poll them with job_status. Leave step out for every automatic step and slides out for every slide of the run. Person steps are answered with answer_step where the template opens them to agents; sign-offs and reviews (the QC check, the PHI decision sheet) are answered by people in Patina. Needs the right to annotate.",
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
        description: "The templates a workflow can follow: id, version, name, unit (slide, case or batch), steps, and whether it can run yet (missing lists the commands Patina does not have yet). Built in: PHI review, slide QC, H&E tumour segmentation, ImmunoProfile-style mIF, cyclic multiplex and debris clean-up, each step marked with its source and, for person steps, sign_off (\"any\" lets an agent answer it with answer_step).",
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
        description: "The signed-in user's review work across projects: each case assigned to them, with its slides' stages, the next slide to review, and counts (to review, second looks, waiting for the PHI check, signed off).",
        schema: || props(json!({}), &[]),
        read_only: true,
        to_request: |_| Ok(ApiCall::get("/api/v1/my-work".to_owned())),
    },
    Tool {
        name: "review_import_candidates",
        title: "Import candidate regions",
        description: "Put regions a detector flagged on queue slides for the reviewer to look at. slides maps a slide id (or a name unique in the queue) to GeoJSON: a FeatureCollection, a Feature or a list of Features. Features without a class become Candidate. Each slide's earlier Candidate boxes are replaced; boxes a reviewer reclassified (to Redact, say) stay. Each slide is saved as a new annotation revision; one bad slide does not stop the rest. At most 200 slides per call. Needs the right to annotate.",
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
        description: "Cell detection models this server can run (StarDist, Cellpose-SAM), whether each is ready, and their parameters. Empty until an administrator downloads models (download_models).",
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
        description: "Administrators only: download models onto the server from where their authors publish them, checking each file's SHA-256, as a background job (poll job_status). Default every model; Cellpose-SAM alone is 1.2 GB.",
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
                    "detector": { "type": "string", "description": "Detector id from list_detectors, such as stardist-he for H&E or stardist-fluo for fluorescence." },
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
];

/// The tool list for `tools/list`.
pub fn tool_list() -> Vec<Value> {
    TOOLS
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "title": t.title,
                "description": t.description,
                "inputSchema": (t.schema)(),
                "annotations": {
                    "readOnlyHint": t.read_only,
                    "destructiveHint": false,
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
    let creds = Credentials::from(&parts);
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
}

impl From<&axum::http::request::Parts> for Credentials {
    fn from(p: &axum::http::request::Parts) -> Self {
        Self {
            authorization: p.headers.get(header::AUTHORIZATION).cloned(),
            cookie: p.headers.get(header::COOKIE).cloned(),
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
    let call = match (tool.to_request)(args) {
        Ok(c) => c,
        Err(e) => return tool_error(e),
    };
    log::info!("mcp: {} calls {name}", caller.user.login);
    let mut req = axum::http::Request::builder()
        .method(call.method)
        .uri(&call.path)
        // The outer request passed the CSRF check already.
        .header(CSRF_HEADER, "1");
    if let Some(a) = &creds.authorization {
        req = req.header(header::AUTHORIZATION, a);
    }
    if let Some(c) = &creds.cookie {
        req = req.header(header::COOKIE, c);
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
        let mut out = tool_error(msg);
        if status == StatusCode::CONFLICT {
            out["structuredContent"] = v;
        }
        return out;
    }
    if call.image {
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        return json!({ "content": [{ "type": "image", "data": data, "mimeType": ctype }] });
    }
    if bytes.is_empty() {
        return json!({ "content": [{ "type": "text", "text": "done" }] });
    }
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let mut out = json!({ "content": [{ "type": "text", "text": v.to_string() }] });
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
