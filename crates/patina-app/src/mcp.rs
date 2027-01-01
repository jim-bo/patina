//! `patina --mcp`: the viewer as a Model Context Protocol server on stdio,
//! and `patina --mcp-http`: the same server over HTTP on localhost.
//!
//! Every registry command becomes an MCP tool (`view.set` is `view_set`,
//! `objects.add` is `objects_add`), with the command's description and its
//! argument schema. Two tools are not commands because they span frames:
//! `screenshot` returns the canvas, a slide region or the whole window as
//! an image, and
//! `wait` returns once every visible tile has loaded.
//!
//! Messages are newline-delimited JSON-RPC 2.0 on stdin and stdout, as the
//! MCP stdio transport specifies; logs go to stderr. Tool calls run on the
//! UI thread through the same queue as `--automation-port`, so an agent's
//! changes land in the undo history and the action log (as `agent`).

#[cfg(not(target_arch = "wasm32"))]
use std::io::{BufRead, Write};

use serde_json::{Value, json};

use crate::automation::Cmd;

/// Protocol versions this server speaks, newest first.
#[cfg(not(target_arch = "wasm32"))]
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Commands that only make sense for a person at the keyboard: they open
/// dialogs or edit the clipboard.
pub(crate) const UI_ONLY: [&str; 8] = [
    "file.open",
    "catalog.browse",
    "file.open-folder",
    "file.open-url",
    "objects.properties",
    "edit.copy",
    "edit.escape",
    "file.demo-multiplex",
];

pub const INSTRUCTIONS: &str = "Patina is a viewer for cancer imaging: pathology slides and radiology scans (CT, MRI, PET). \
The series_* tools open and read a scan slice by slice; when asked to mark or annotate something on a scan, outline it with series_marks, \
which Patina draws and lists for the person, and say that it is not saved. anatomy_outline has a model outline the organs, bones, muscles and vessels on a CT, with volumes; nobody has checked them, so say so. The rest of this is about slides. \
Coordinates are level-0 slide pixels (x right, y down). Start with state_get to see the open slide, \
its size, pixel size (microns_per_pixel) and the visible region; open one with file_open_path or file_demo. \
Use view_set to move the view and screenshot to look (pass region to see a slide area without changing the view, or window: true to see the whole app as the person does). \
Annotations are QuPath-compatible GeoJSON: objects_get reads them with measurements, objects_add / objects_update / \
edit_delete change them, objects_classes lists classes. Every change to them can be undone with edit_undo and is recorded \
in state_action_log with source 'agent'. The person may be watching and editing too. \
When you examine a slide, tell the person what you see in Patina itself, not only in your own chat: \
notes_start names your session (pass agent, your name), notes_post posts narration as you go and observations, \
findings and a closing summary, each anchored where you saw it (anchor \"view\" or {\"region\": [x0, y0, x1, y1]}); \
post anything the person should check as kind finding, and numbers only from Patina's tools. \
Word notes as a pathologist or radiologist would: describe what you see before what it may mean, write 'not seen' rather than 'absent' \
and say what you looked at, put how sure you are in confidence and the reason in the text, and never word a finding as a diagnosis. \
notes_focus shows where you are looking without moving their view; notes_list shows their replies and which \
findings they accepted or rejected; notes_end closes with a summary. \
notes_ask asks the person a question and waits for the answer (up to timeout seconds). \
When they ask you to stay on a slide, loop notes_wait: it returns when they reply, ask you something, \
review a finding, or pause, resume or stop you. If they pause you, your calls wait; if they stop you, \
stop working on that slide and tell your user. \
The person's screen is theirs: unless they turned Follow on, a call that opens a slide or project or goes to another place \
puts a card on their screen and waits up to 50 seconds for their answer, so tell your user to look at Patina. \
A reply with moved: false means their slide, view and place stayed as they were, \
so don't go on as if yours had opened. \
Slides are worth more with their patients' data (age, stage, grade, follow-up): project_info and catalog_add_to_project \
list the studies that have none under patient_data_missing, with the next step for each. Offer it to the person once, \
and do it with clinical_add_published or clinical_import. \
What can't be undone (writing a file, clearing cells, deleting a registration, a figure's panel or a classifier) \
asks on the same card every time, Follow on or off; done: false in the reply means the person said no or didn't answer, and nothing was done. \
Whatever else you change shows on their screen, with Undo where there is one.";

/// The MCP tool name for a command id.
pub fn tool_name(id: &str) -> String {
    id.replace(['.', '-'], "_")
}

/// The MCP tool list from the registry's commands.
pub fn tools(commands: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = commands
        .iter()
        .filter(|c| !UI_ONLY.contains(&c["id"].as_str().unwrap_or("")))
        .map(|c| {
            let mut desc = c["description"].as_str().unwrap_or("").to_owned();
            if desc.is_empty() {
                desc = c["label"].as_str().unwrap_or("").to_owned();
            }
            if c["needs_slide"].as_bool() == Some(true) {
                desc += " Needs an open slide.";
            }
            if c["needs_project"].as_bool() == Some(true) {
                desc += " Needs an open project.";
            }
            let schema = match &c["params"] {
                Value::Null => json!({ "type": "object", "properties": {} }),
                p => p.clone(),
            };
            let id = c["id"].as_str().unwrap_or("");
            // One that writes a file reads Patina only, but not the disk.
            let permanent = crate::ask::permanent(id);
            let read_only = c["read_only"].as_bool().unwrap_or(false) && !permanent;
            json!({
                "name": tool_name(id),
                "title": c["label"],
                "description": desc,
                "inputSchema": schema,
                "annotations": { "readOnlyHint": read_only, "destructiveHint": permanent },
            })
        })
        .collect();
    out.push(json!({
        "name": "screenshot",
        "title": "Screenshot",
        "description": "See the slide canvas as an image, with annotations drawn. Waits until every visible tile has loaded. With region [x0, y0, x1, y1] (level-0 slide pixels) it fits that region, captures it, and puts the view back. The text part gives the slide region shown. With window: true it is the whole app window instead, exactly as the person has it: bars, panels, open menus, dialogs and messages, on any screen, with no slide needed, and nothing is moved or hidden. The one difference is identifying details the agent may not read: on the PHI decision sheet real values are masked, and label and macro images are covered. The system's own parts (the Mac menu bar, file pickers, other apps) are not in it. The text part then also gives scale (image pixels per window point), canvas (the slide's area in the image) and settled (false when the app was still loading).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "region": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4},
                "window": {"type": "boolean", "description": "The whole app window, not only the slide (default false). Not with region."},
                "max_size": {"type": "integer", "description": "Longest edge in pixels (default 1024, or 1568 with window)."}
            }
        },
        "annotations": { "readOnlyHint": true },
    }));
    out.push(json!({
        "name": "wait",
        "title": "Wait for tiles and analysis",
        "description": "Return once every visible tile, the overview and slide images have loaded, and any running cell detection or slide registration has finished.",
        "inputSchema": { "type": "object", "properties": {} },
        "annotations": { "readOnlyHint": true },
    }));
    out
}

/// Commands that need this computer's files or a desktop-only feature, so
/// the browser build offers them to neither agents nor the DOM layer.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub const DESKTOP_ONLY: &[&str] = &[
    "file.open-path",
    "file.import-annotations",
    "file.export-annotations",
    "file.export-notes",
    "file.import-notes",
    "project.new",
    "project.open",
    "project.recent",
    "project.import-csv",
    "clinical.import",
    "clinical.add-published",
    "project.relink",
    "analysis.download-models",
    "analysis.download-status",
    "analysis.list-models",
    "settings.data-folder",
    "detections.export-csv",
    "detections.export-geojson",
    "detections.import-geojson",
    // The page signs in with its own form; agents use the session as is.
    "server.sign-in",
    "server.sign-in-sso",
    "server.sign-in-device",
];

/// What an agent is offered on a view-only site (patina.bio), where nobody
/// signs in and nothing can be changed: what a visitor can do there, and
/// what reads the slide or scan on screen. A new command is left out until
/// it is listed here. `web/patina.js` adds `find_slides` and `open_slide`,
/// and `e2e/shell/view-only.mjs` calls every one.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub const VISITOR: &[&str] = &[
    "state.get",
    // The view, and what is drawn on the slide.
    "view.set",
    "view.fit",
    "view.annotations",
    "view.annotation-names",
    "view.detections",
    "view.qc-outlines",
    "view.qc-blackout",
    // How it looks.
    "image.adjust",
    "image.reset",
    "image.auto-range",
    "image.reset-channels",
    "image.show-all-channels",
    "image.hide-all-channels",
    "image.set-channel",
    "image.pixel",
    "channels.views",
    "channels.view",
    // The published annotations and cells.
    "layers.list",
    "layers.describe",
    "objects.get",
    "objects.select",
    "objects.classes",
    "detections.summary",
    "detections.table",
    "detections.select",
    "detections.show-class",
    "detections.color-by",
    "genes.list",
    "genes.sets",
    "multiplex.markers",
    "multiplex.gating",
    "multiplex.histogram",
    "multiplex.counts",
    "stats.summary",
    "stats.histogram",
    "stats.scatter",
    "stats.class-means",
    "selection.set",
    "selection.get",
    "selection.clear",
    // The open project.
    "project.info",
    "project.list-slides",
    "project.slide",
    // Two slides at once.
    "compare.layout",
    "compare.open",
    "compare.close",
    "compare.view",
    "compare.state",
    "compare.link",
    "compare.map-point",
    "compare.overlay",
    "compare.lens",
    "registration.list",
    "registration.show",
    // Scans.
    "series.state",
    "series.slice",
    "series.window",
    "series.invert",
    "series.zoom",
    "series.show",
    "series.choose",
    "series.probe",
    "series.marks",
    "series.outlines",
    "series.structure",
];

/// Commands as the MCP tool list, without the desktop-only ones. Those for
/// a view-only site ([`VISITOR`]) say `visitor: true`.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub fn web_tools(commands: &[Value]) -> Vec<Value> {
    let commands: Vec<Value> = commands
        .iter()
        .filter(|c| !DESKTOP_ONLY.contains(&c["id"].as_str().unwrap_or("")))
        .cloned()
        .collect();
    let mut tools = tools(&commands);
    // Keep the command's id and menu, for the DOM layer.
    for t in &mut tools {
        if let Some(c) = commands
            .iter()
            .find(|c| tool_name(c["id"].as_str().unwrap_or("")) == t["name"])
        {
            t["command"] = c["id"].clone();
            t["menu"] = c["menu"].clone();
        }
        // `screenshot` and `wait` have no command, and only look.
        t["visitor"] = t["command"]
            .as_str()
            .is_none_or(|id| VISITOR.contains(&id))
            .into();
    }
    tools
}

/// How a tool call becomes an automation command.
pub fn to_cmd(name: &str, args: &Value, commands: &[Value]) -> Result<Cmd, String> {
    match name {
        "screenshot" => {
            let region = args["region"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_f64).collect::<Vec<_>>())
                .filter(|r| r.len() == 4)
                .map(|r| [r[0], r[1], r[2], r[3]]);
            if !args["region"].is_null() && region.is_none() {
                return Err("region must be [x0, y0, x1, y1]".into());
            }
            let window = args["window"].as_bool().unwrap_or(false);
            if window && region.is_some() {
                return Err("give region or window, not both".into());
            }
            // Text in the panels needs more pixels than tissue does.
            let default = if window { 1568 } else { 1024 };
            let max_size = args["max_size"].as_u64().unwrap_or(default).clamp(64, 4096) as u32;
            Ok(Cmd::Capture {
                region,
                max_size,
                window,
            })
        }
        "wait" => Ok(Cmd::Wait),
        "notes_wait" | "notes_ask" => Ok(Cmd::NotesAwait {
            ask: name == "notes_ask",
            args: if args.is_null() {
                json!({})
            } else {
                args.clone()
            },
            timeout: args["timeout"]
                .as_f64()
                .unwrap_or(crate::notes::WAIT_DEFAULT)
                .clamp(0.0, crate::notes::WAIT_MAX),
            since: 0,
            posted: None,
        }),
        _ => {
            let ids = || commands.iter().filter_map(|c| c["id"].as_str());
            // A tool named after a renamed command runs the new one, if
            // this tool list offers it.
            let id = ids()
                .find(|id| tool_name(id) == name)
                .or_else(|| {
                    crate::extensions::RENAMED
                        .iter()
                        .find(|(old, _)| tool_name(old) == name)
                        .and_then(|(_, new)| ids().find(|id| id == new))
                })
                .filter(|id| !UI_ONLY.contains(id))
                .ok_or_else(|| format!("unknown tool {name}"))?;
            let args = if args.is_null() {
                json!({})
            } else {
                args.clone()
            };
            Ok(Cmd::Run(id.to_owned(), args))
        }
    }
}

/// The `result` of a `tools/call`, from the automation reply line.
pub fn call_result(name: &str, reply: &str) -> Value {
    let r: Value = serde_json::from_str(reply).unwrap_or(json!({ "ok": false, "error": reply }));
    if r["ok"] != true {
        let msg = r["error"].as_str().unwrap_or("failed").to_owned();
        return json!({ "content": [{ "type": "text", "text": msg }], "isError": true });
    }
    let v = &r["result"];
    if name == "screenshot" {
        let mut meta = v.clone();
        if let Some(m) = meta.as_object_mut() {
            m.remove("data");
            m.remove("mime_type");
        }
        return json!({
            "content": [
                { "type": "image", "data": v["data"], "mimeType": v["mime_type"] },
                { "type": "text", "text": meta.to_string() },
            ],
        });
    }
    let text = match v {
        Value::Null => "done".to_owned(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let mut out = json!({ "content": [{ "type": "text", "text": text }] });
    if v.is_object() {
        out["structuredContent"] = v.clone();
    }
    out
}

/// Answer one JSON-RPC message. `call` runs an automation command on the
/// UI thread and returns its reply line. Notifications get no answer.
#[cfg(not(target_arch = "wasm32"))]
pub fn handle(
    msg: &Value,
    commands: &[Value],
    call: &mut dyn FnMut(Cmd) -> Result<String, String>,
) -> Option<Value> {
    let id = msg.get("id").cloned()?;
    let method = msg["method"].as_str().unwrap_or("");
    let params = &msg["params"];
    let result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or(VERSIONS[0]);
            let version = VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "patina-desktop", "title": "Patina desktop", "version": env!("CARGO_PKG_VERSION") },
                "instructions": format!(
                    "{INSTRUCTIONS} This is patina-desktop: it drives the Patina app on this computer. \
            For a Patina server's projects without a viewer, use the server's own MCP (patina-server)."
                ),
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools(commands) })),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            match to_cmd(name, &params["arguments"], commands) {
                Err(e) => {
                    Ok(json!({ "content": [{ "type": "text", "text": e }], "isError": true }))
                }
                Ok(cmd) => match call(cmd) {
                    Ok(reply) => Ok(call_result(name, &reply)),
                    Err(e) => Err((-32603, e)),
                },
            }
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

/// Serve MCP on stdin and stdout on a background thread. When stdin
/// closes the client has gone, so the viewer quits.
#[cfg(not(target_arch = "wasm32"))]
pub fn serve_stdio(
    commands: Vec<Value>,
    mut call: impl FnMut(Cmd) -> Result<String, String> + Send + 'static,
) {
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut stdout = std::io::stdout();
        log::info!("MCP server ready on stdio");
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            let answer = match serde_json::from_str::<Value>(&line) {
                Ok(Value::Array(batch)) => {
                    let out: Vec<Value> = batch
                        .iter()
                        .filter_map(|m| handle(m, &commands, &mut call))
                        .collect();
                    (!out.is_empty()).then_some(Value::Array(out))
                }
                Ok(msg) => handle(&msg, &commands, &mut call),
                Err(e) => Some(json!({
                    "jsonrpc": "2.0", "id": null,
                    "error": { "code": -32700, "message": format!("parse error: {e}") }
                })),
            };
            if let Some(a) = answer
                && writeln!(stdout, "{a}")
                    .and_then(|()| stdout.flush())
                    .is_err()
            {
                break;
            }
        }
        log::info!("MCP client closed stdin; quitting");
        let _ = call(Cmd::Quit);
    });
}

/// The environment variable with an approved AI connection's token, for
/// `--mcp` (over HTTP the token is the bearer token itself).
#[cfg(not(target_arch = "wasm32"))]
pub const AI_TOKEN: &str = "PATINA_AI_TOKEN";

/// The default address for `--mcp-http`.
#[cfg(not(target_arch = "wasm32"))]
pub const HTTP_DEFAULT: &str = "127.0.0.1:7273";

/// A new random bearer token for `--mcp-http`: 32 random bytes, base64url.
#[cfg(not(target_arch = "wasm32"))]
pub fn new_token() -> Result<String, String> {
    patina_server::auth::new_token().map_err(|e| e.to_string())
}

/// Serve MCP over HTTP at `POST http://ADDR/mcp` on a background thread,
/// for clients that may not start stdio servers. The transport is the
/// stateless Streamable HTTP one `patina-server` uses: a POST carries one
/// JSON-RPC message or a batch and gets a JSON reply; notifications get
/// 202 Accepted and no body; GET is 405 because there is no event stream.
/// Every request needs `Authorization: Bearer <token>`: `token`, or that of
/// an AI connection approved on this computer. `call` is given the one that
/// came. Requests a
/// browser sends from another site (a foreign `Origin`) are refused.
///
/// Unlike stdio, a client going away does not quit the viewer: several
/// clients can connect, one after another or at once (their tool calls
/// run one at a time). Returns the bound address, so ADDR may use port 0.
#[cfg(not(target_arch = "wasm32"))]
pub fn serve_http(
    addr: std::net::SocketAddr,
    token: String,
    approvals: Option<std::sync::Arc<patina_server::agents::Local>>,
    commands: Vec<Value>,
    call: impl FnMut(Cmd, &str) -> Result<String, String> + Send + 'static,
) -> std::io::Result<std::net::SocketAddr> {
    use std::sync::{Arc, Mutex};

    if !addr.ip().is_loopback() {
        log::warn!(
            "serving the desktop MCP on {addr}, not this computer only: anyone who can reach it \
             and has the token can drive Patina, over plain HTTP. Use 127.0.0.1 unless you mean it."
        );
    }
    let listener = std::net::TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    let bound = listener.local_addr()?;
    let state = Arc::new(HttpState {
        token,
        approvals,
        commands,
        call: Mutex::new(Box::new(call)),
    });
    std::thread::Builder::new()
        .name("mcp-http".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => return log::error!("MCP over HTTP: {e}"),
            };
            rt.block_on(async move {
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(l) => l,
                    Err(e) => return log::error!("MCP over HTTP: {e}"),
                };
                let app = axum::Router::new()
                    .route(
                        "/mcp",
                        axum::routing::post(http_post)
                            .get(http_no_stream)
                            .delete(http_no_stream),
                    )
                    .with_state(state);
                if let Err(e) = axum::serve(listener, app).await {
                    log::error!("MCP over HTTP stopped: {e}");
                }
            });
        })?;
    log::info!("MCP server ready on http://{bound}/mcp");
    Ok(bound)
}

#[cfg(not(target_arch = "wasm32"))]
type BoxedCall = Box<dyn FnMut(Cmd, &str) -> Result<String, String> + Send>;

#[cfg(not(target_arch = "wasm32"))]
struct HttpState {
    token: String,
    approvals: Option<std::sync::Arc<patina_server::agents::Local>>,
    commands: Vec<Value>,
    /// Calls wait for the UI thread; one at a time, whoever is calling.
    call: std::sync::Mutex<BoxedCall>,
}

/// No messages of our own to send, so no event stream.
#[cfg(not(target_arch = "wasm32"))]
async fn http_no_stream() -> axum::response::Response {
    use axum::http::{StatusCode, header};
    use axum::response::IntoResponse;
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, "POST")],
        "this MCP server answers POSTs only",
    )
        .into_response()
}

/// A browser always sends `Origin`; it must name this server (DNS
/// rebinding and other sites' pages are refused).
#[cfg(not(target_arch = "wasm32"))]
fn http_origin_ok(headers: &axum::http::HeaderMap) -> bool {
    use axum::http::header;
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    origin
        .to_str()
        .ok()
        .and_then(|o| o.split_once("://").map(|(_, rest)| rest))
        .is_some_and(|o| o == host)
}

/// The request's bearer token.
#[cfg(not(target_arch = "wasm32"))]
fn http_bearer(headers: &axum::http::HeaderMap) -> Option<&str> {
    headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

/// Whether `given` is the token, compared in constant time.
#[cfg(not(target_arch = "wasm32"))]
fn http_token_ok(given: &str, token: &str) -> bool {
    let (a, b) = (given.as_bytes(), token.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

#[cfg(not(target_arch = "wasm32"))]
async fn http_post(
    axum::extract::State(state): axum::extract::State<std::sync::Arc<HttpState>>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::http::{StatusCode, header};
    use axum::response::IntoResponse;

    if !http_origin_ok(&headers) {
        return (
            StatusCode::FORBIDDEN,
            "cross-origin MCP requests are refused",
        )
            .into_response();
    }
    let given = http_bearer(&headers).unwrap_or_default().to_owned();
    if !http_token_ok(&given, &state.token)
        && match &state.approvals {
            Some(a) => a.approved(&given).await.is_none(),
            None => true,
        }
    {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer realm=\"patina-desktop\"")],
            "missing or wrong token: send Authorization: Bearer <the token in mcp-token>",
        )
            .into_response();
    }
    let msg: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return axum::Json(json!({
                "jsonrpc": "2.0", "id": null,
                "error": { "code": -32700, "message": format!("parse error: {e}") }
            }))
            .into_response();
        }
    };
    // Tool calls block until the UI thread has run them.
    let answer = tokio::task::spawn_blocking(move || {
        let mut call = state.call.lock().unwrap_or_else(|p| p.into_inner());
        let mut call = |cmd| call(cmd, &given);
        match msg {
            Value::Array(batch) => {
                let out: Vec<Value> = batch
                    .iter()
                    .filter_map(|m| handle(m, &state.commands, &mut call))
                    .collect();
                (!out.is_empty()).then_some(Value::Array(out))
            }
            msg => handle(&msg, &state.commands, &mut call),
        }
    })
    .await;
    match answer {
        Ok(Some(a)) => axum::Json(a).into_response(),
        // Notifications and responses only.
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands() -> Vec<Value> {
        let r = patina_api::Registry::with(&[&crate::Builtins]);
        r.commands()
            .iter()
            .map(patina_api::Command::describe_json)
            .collect()
    }

    #[test]
    fn lists_registry_commands_as_tools() {
        let cmds = commands();
        let list = handle(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
            &cmds,
            &mut |_| unreachable!(),
        )
        .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        for n in [
            "objects_add",
            "objects_get",
            "view_set",
            "edit_undo",
            "state_get",
            "screenshot",
        ] {
            assert!(names.contains(&n), "{n} missing from {names:?}");
        }
        assert!(!names.contains(&"objects_properties"));
        for t in tools {
            let n = t["name"].as_str().unwrap();
            assert!(
                n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && n.len() <= 64,
                "{n}"
            );
            assert_eq!(t["inputSchema"]["type"], "object", "{n}");
            assert!(!t["description"].as_str().unwrap().is_empty(), "{n}");
        }
    }

    #[test]
    fn the_browser_build_leaves_out_desktop_only_commands() {
        let r = crate::extensions::registry();
        let cmds: Vec<Value> = r
            .commands()
            .iter()
            .map(patina_api::Command::describe_json)
            .collect();
        let tools = web_tools(&cmds);
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        for n in [
            "view_set",
            "state_get",
            "server_open_project",
            "objects_add",
            "screenshot",
        ] {
            assert!(names.contains(&n), "{n} missing");
        }
        for n in [
            "file_open_path",
            "server_sign_in",
            "server_sign_in_sso",
            "server_sign_in_device",
            "project_new",
        ] {
            assert!(!names.contains(&n), "{n} should be left out");
        }
        let t = tools.iter().find(|t| t["name"] == "view_set").unwrap();
        assert_eq!(t["command"], "view.set");
        assert_eq!(t["menu"], "View");
    }

    #[test]
    fn a_view_only_site_offers_only_what_a_visitor_can_do() {
        let r = crate::extensions::registry();
        for id in VISITOR {
            assert!(r.get(id).is_some(), "there is no command {id}");
            assert!(
                !DESKTOP_ONLY.contains(id) && !UI_ONLY.contains(id) && !crate::ask::permanent(id),
                "{id} is not for a visitor"
            );
        }
        let cmds: Vec<Value> = r
            .commands()
            .iter()
            .map(patina_api::Command::describe_json)
            .collect();
        let tools = web_tools(&cmds);
        let visitor: Vec<&str> = tools
            .iter()
            .filter(|t| t["visitor"] == true)
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(visitor.len(), VISITOR.len() + 2);
        for n in ["screenshot", "wait", "view_set"] {
            assert!(visitor.contains(&n), "{n} missing");
        }
        assert!(!visitor.contains(&"objects_add"));
    }

    #[test]
    fn initialize_negotiates_and_notifications_are_silent() {
        let cmds = commands();
        let init = handle(
            &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}),
            &cmds,
            &mut |_| unreachable!(),
        )
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(init["result"]["serverInfo"]["name"], "patina-desktop");
        assert!(
            handle(
                &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                &cmds,
                &mut |_| unreachable!()
            )
            .is_none()
        );
        let bad = handle(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "nope"}),
            &cmds,
            &mut |_| unreachable!(),
        )
        .unwrap();
        assert_eq!(bad["error"]["code"], -32601);
    }

    #[test]
    fn a_screenshot_is_of_the_canvas_a_region_or_the_window() {
        let shot = |args: Value| to_cmd("screenshot", &args, &[]);
        assert_eq!(
            shot(json!({"window": true})).unwrap(),
            Cmd::Capture {
                region: None,
                max_size: 1568,
                window: true
            }
        );
        assert_eq!(
            shot(json!({})).unwrap(),
            Cmd::Capture {
                region: None,
                max_size: 1024,
                window: false
            }
        );
        assert!(shot(json!({"window": true, "region": [0, 0, 9, 9]})).is_err());
    }

    #[test]
    fn tool_calls_become_automation_commands() {
        let cmds = commands();
        let mut seen = Vec::new();
        let r = handle(
            &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "objects_add", "arguments": {"rectangle": [0, 0, 5, 5]}}}),
            &cmds,
            &mut |c| {
                seen.push(c);
                Ok(r#"{"ok":true,"result":{"id":"abc"}}"#.into())
            },
        )
        .unwrap();
        assert_eq!(
            seen[0],
            Cmd::Run("objects.add".into(), json!({"rectangle": [0, 0, 5, 5]}))
        );
        assert_eq!(r["result"]["structuredContent"]["id"], "abc");

        let r = handle(
            &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "screenshot", "arguments": {"region": [0, 0, 100, 100]}}}),
            &cmds,
            &mut |c| {
                assert!(matches!(c, Cmd::Capture { region: Some(_), .. }));
                Ok(r#"{"ok":true,"result":{"mime_type":"image/png","data":"AAAA","width":1,"height":1,"region":[0,0,1,1]}}"#.into())
            },
        )
        .unwrap();
        assert_eq!(r["result"]["content"][0]["type"], "image");

        let r = handle(
            &json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "edit_undo", "arguments": {}}}),
            &cmds,
            &mut |_| Ok(r#"{"ok":false,"error":"no slide open"}"#.into()),
        )
        .unwrap();
        assert_eq!(r["result"]["isError"], true);
    }

    #[test]
    fn old_tool_names_run_renamed_commands() {
        let cmds = commands();
        let cmd = to_cmd("image_channels_show_all", &json!({}), &cmds).unwrap();
        assert_eq!(cmd, Cmd::Run("image.show-all-channels".into(), json!({})));
        let list = tools(&cmds);
        assert!(!list.iter().any(|t| t["name"] == "image_channels_show_all"));
        // Not offered when the new command is not in this tool list.
        assert!(to_cmd("stats_view_open", &json!({}), &cmds).is_err());
    }
}
