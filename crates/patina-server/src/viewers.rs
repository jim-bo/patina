//! The viewer relay: open Patina windows and browser tabs that agents can
//! drive through this server's `/mcp`.
//!
//! A window opens a WebSocket to `/api/v1/viewers/connect`, signed in like
//! any other client, and sends `hello` with its name and the MCP tools it
//! offers (the same list `patina --mcp` gives). The server keeps it in
//! memory, never in the database. `viewer_call` on `/mcp` (or
//! `POST /api/v1/viewers/call`) sends `{type: "call", id, tool,
//! arguments}` down that socket; the window runs it as an agent's command
//! (it lands in undo and the action log) and answers `{type: "result",
//! id, result}` with the MCP result, images included.
//!
//! A viewer is only ever seen and driven by the user who connected it:
//! not by admins, and guests cannot connect one.
//!
//! Messages, as JSON text frames:
//!
//! * window to server: `hello` (first, within 10 s), `result`, `state`
//!   (what is open, shown by `list_viewers`).
//! * server to window: `welcome` (with the viewer's id), `call`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc, oneshot};

use crate::error::{ApiError, ApiResult, ErrorBody};
use crate::server::{Caller, Server};

type St = State<Arc<Server>>;

/// Viewers one user may have connected at once.
pub const MAX_PER_USER: usize = 8;
/// Calls running at once in one viewer.
pub const MAX_IN_FLIGHT: usize = 4;
/// How long a call may take.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(120);
/// A viewer that sends nothing (pongs included) for this long is dropped.
const IDLE: Duration = Duration::from_secs(60);
const PING_EVERY: Duration = Duration::from_secs(20);
const HELLO_WITHIN: Duration = Duration::from_secs(10);

/// Every connected viewer.
#[derive(Default)]
pub struct Viewers {
    list: Mutex<Vec<Arc<Viewer>>>,
    next: AtomicU64,
}

/// One open window or tab.
pub struct Viewer {
    pub id: String,
    pub user: i64,
    pub name: String,
    /// `desktop` or `web`.
    pub kind: String,
    pub version: String,
    /// The address the window reached this server at, for opening its
    /// projects there.
    pub server_url: String,
    /// The MCP tools it offers.
    pub tools: Vec<Value>,
    pub since: String,
    state: Mutex<Value>,
    tx: mpsc::UnboundedSender<Message>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    next_call: AtomicU64,
    slots: Semaphore,
}

/// Why a relayed call failed.
#[derive(Debug)]
pub enum CallError {
    Busy,
    Timeout,
    Disconnected,
    UnknownTool(String),
}

impl From<CallError> for ApiError {
    fn from(e: CallError) -> Self {
        match e {
            CallError::Busy => ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                format!(
                    "the viewer is already running {MAX_IN_FLIGHT} calls; wait for one to finish"
                ),
            ),
            CallError::Timeout => ApiError::new(
                StatusCode::GATEWAY_TIMEOUT,
                format!(
                    "the viewer did not answer within {} s",
                    CALL_TIMEOUT.as_secs()
                ),
            ),
            CallError::Disconnected => ApiError::new(
                StatusCode::BAD_GATEWAY,
                "the viewer disconnected (its window closed, or the connection dropped)",
            ),
            CallError::UnknownTool(t) => ApiError::not_found(format!(
                "this viewer has no tool {t}; viewer_tools lists what it offers"
            )),
        }
    }
}

impl Viewer {
    /// Run `tool` in the window and return its MCP result.
    pub async fn call(&self, tool: &str, arguments: Value) -> Result<Value, CallError> {
        if !self.tools.iter().any(|t| t["name"] == tool) {
            return Err(CallError::UnknownTool(tool.to_owned()));
        }
        let _slot = self.slots.try_acquire().map_err(|_| CallError::Busy)?;
        let id = self.next_call.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        self.pending.lock().expect("pending").insert(id, tx);
        let msg = json!({ "type": "call", "id": id, "tool": tool, "arguments": arguments });
        if self.tx.send(Message::Text(msg.to_string().into())).is_err() {
            self.pending.lock().expect("pending").remove(&id);
            return Err(CallError::Disconnected);
        }
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(_)) => Err(CallError::Disconnected),
            Err(_) => {
                self.pending.lock().expect("pending").remove(&id);
                Err(CallError::Timeout)
            }
        }
    }

    /// What `list_viewers` shows.
    pub fn summary(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "kind": self.kind,
            "version": self.version,
            "connected_since": self.since,
            "state": *self.state.lock().expect("state"),
        })
    }

    fn answer(&self, id: u64, result: Value) {
        if let Some(tx) = self.pending.lock().expect("pending").remove(&id) {
            let _ = tx.send(result);
        }
    }
}

impl Viewers {
    /// The user's viewers, oldest first.
    pub fn of(&self, user: i64) -> Vec<Arc<Viewer>> {
        self.list
            .lock()
            .expect("viewers")
            .iter()
            .filter(|v| v.user == user)
            .cloned()
            .collect()
    }

    /// The user's viewer `id`, or their only one when `id` is `None`.
    pub fn pick(&self, user: i64, id: Option<&str>) -> ApiResult<Arc<Viewer>> {
        let mine = self.of(user);
        match id.filter(|s| !s.is_empty()) {
            Some(id) => mine.into_iter().find(|v| v.id == id).ok_or_else(|| {
                ApiError::not_found(format!(
                    "no viewer {id} of yours is connected; list_viewers shows them"
                ))
            }),
            None => match mine.len() {
                0 => Err(ApiError::not_found(
                    "no Patina window is connected to this server: open Patina (or a browser tab \
                     with \"Let agents drive this tab\" on), signed in as you",
                )),
                1 => Ok(mine.into_iter().next().expect("one")),
                _ => Err(ApiError::new(
                    StatusCode::CONFLICT,
                    format!(
                        "{} viewers are connected; say which with viewer: {}",
                        mine.len(),
                        mine.iter()
                            .map(|v| format!("{} ({})", v.id, v.name))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )),
            },
        }
    }

    fn add(&self, v: Arc<Viewer>) {
        self.list.lock().expect("viewers").push(v);
    }

    fn remove(&self, id: &str) {
        self.list.lock().expect("viewers").retain(|v| v.id != id);
    }
}

#[derive(Deserialize)]
struct Hello {
    #[serde(rename = "type")]
    kind_of: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    server: String,
    #[serde(default)]
    tools: Vec<Value>,
    #[serde(default)]
    state: Value,
}

/// `GET /viewers/connect`: a window joins the relay (WebSocket).
#[utoipa::path(
    get,
    path = "/api/v1/viewers/connect",
    tag = "viewers",
    summary = "Join the viewer relay: a WebSocket that lets the user's agents drive this window",
    responses(
        (status = 101, description = "Switching to the WebSocket"),
        (status = 401, description = "Not signed in", body = ErrorBody),
        (status = 403, description = "A guest, another site's page, or too many viewers", body = ErrorBody)
    )
)]
pub(crate) async fn connect(
    State(st): St,
    c: Caller,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    if !same_origin(&headers) {
        return Err(ApiError::forbidden(
            "another site's page may not connect a viewer",
        ));
    }
    if st.db.is_guest(c.user.id)? {
        return Err(ApiError::forbidden("guests cannot connect a viewer"));
    }
    if st.viewers.of(c.user.id).len() >= MAX_PER_USER {
        return Err(ApiError::forbidden(format!(
            "{MAX_PER_USER} viewers are connected already; close one"
        )));
    }
    let user = c.user.id;
    let hash = c.token_hash().to_owned();
    Ok(ws
        .max_message_size(64 << 20)
        .on_upgrade(move |sock| run(st, user, hash, sock)))
}

/// A browser always sends `Origin` with a WebSocket; it must be this
/// server. Apps send none.
fn same_origin(h: &HeaderMap) -> bool {
    let Some(origin) = h.get(header::ORIGIN) else {
        return true;
    };
    let host = h
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    origin
        .to_str()
        .ok()
        .and_then(|o| o.split_once("://").map(|(_, rest)| rest))
        .is_some_and(|o| o == host)
}

async fn run(st: Arc<Server>, user: i64, token_hash: String, mut sock: WebSocket) {
    // `hello` first.
    let hello = match tokio::time::timeout(HELLO_WITHIN, sock.recv()).await {
        Ok(Some(Ok(Message::Text(t)))) => serde_json::from_str::<Hello>(&t).ok(),
        _ => None,
    };
    let Some(hello) = hello.filter(|h| h.kind_of == "hello") else {
        let _ = sock
            .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                code: 1002,
                reason: "send hello first".into(),
            })))
            .await;
        return;
    };
    let (tx, mut rx) = mpsc::unbounded_channel();
    let n = st.viewers.next.fetch_add(1, Ordering::Relaxed) + 1;
    let tools: Vec<Value> = hello
        .tools
        .into_iter()
        .filter(|t| t["name"].as_str().is_some_and(|n| !n.is_empty()))
        .collect();
    let viewer = Arc::new(Viewer {
        id: format!("v{n}"),
        user,
        name: if hello.name.trim().is_empty() {
            format!("Patina viewer {n}")
        } else {
            hello.name.trim().chars().take(120).collect()
        },
        kind: if hello.kind == "web" {
            "web"
        } else {
            "desktop"
        }
        .into(),
        version: hello.version,
        server_url: hello.server,
        tools,
        since: crate::db::now(),
        state: Mutex::new(hello.state),
        tx,
        pending: Mutex::new(HashMap::new()),
        next_call: AtomicU64::new(0),
        slots: Semaphore::new(MAX_IN_FLIGHT),
    });
    st.viewers.add(viewer.clone());
    log::info!(
        "viewer {} connected for user {user}: {}",
        viewer.id,
        viewer.name
    );
    let welcome = json!({ "type": "welcome", "id": viewer.id });
    let mut alive = sock
        .send(Message::Text(welcome.to_string().into()))
        .await
        .is_ok();
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    let mut last_heard = tokio::time::Instant::now();
    while alive {
        tokio::select! {
            msg = sock.recv() => match msg {
                Some(Ok(m)) => {
                    last_heard = tokio::time::Instant::now();
                    match m {
                        Message::Text(t) => handle(&viewer, &t),
                        Message::Close(_) => alive = false,
                        _ => {}
                    }
                }
                _ => alive = false,
            },
            out = rx.recv() => match out {
                Some(m) => alive = sock.send(m).await.is_ok(),
                None => alive = false,
            },
            _ = ping.tick() => {
                // A signed-out or disabled account loses its viewers too.
                let still = matches!(st.db.user_for_token(&token_hash), Ok(Some(u)) if u.id == user);
                alive = still
                    && last_heard.elapsed() < IDLE
                    && sock.send(Message::Ping(Vec::new().into())).await.is_ok();
            }
        }
    }
    st.viewers.remove(&viewer.id);
    // Waiting calls learn the viewer is gone.
    viewer.pending.lock().expect("pending").clear();
    log::info!("viewer {} disconnected", viewer.id);
}

fn handle(viewer: &Viewer, text: &str) {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return;
    };
    match v["type"].as_str() {
        Some("result") => {
            if let Some(id) = v["id"].as_u64() {
                let result = match v.get("result") {
                    Some(r) if r.is_object() => r.clone(),
                    _ => json!({
                        "content": [{ "type": "text", "text": "the viewer sent no result" }],
                        "isError": true
                    }),
                };
                viewer.answer(id, result);
            }
        }
        Some("state") => *viewer.state.lock().expect("state") = v["state"].clone(),
        _ => {}
    }
}

// ---- REST: what /mcp's viewer tools replay ----

/// `GET /viewers`: the caller's connected viewers.
#[utoipa::path(
    get,
    path = "/api/v1/viewers",
    tag = "viewers",
    summary = "Your connected Patina windows and browser tabs",
    responses((status = 200, description = "{\"viewers\": [...]}"), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn list(State(st): St, c: Caller) -> Json<Value> {
    let v: Vec<Value> = st
        .viewers
        .of(c.user.id)
        .iter()
        .map(|v| v.summary())
        .collect();
    Json(json!({ "viewers": v }))
}

/// `GET /viewers/{v}`: one viewer, with the tools it offers.
#[utoipa::path(
    get,
    path = "/api/v1/viewers/{v}",
    tag = "viewers",
    summary = "One of your viewers and the tools it offers (\"-\" for your only one)",
    params(("v" = String, Path, description = "Viewer id from GET /viewers, or - for your only one")),
    responses((status = 200, description = "The viewer, with tools"), (status = 404, description = "No such viewer of yours", body = ErrorBody))
)]
pub(crate) async fn get_one(
    State(st): St,
    c: Caller,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> ApiResult<Json<Value>> {
    let v = st
        .viewers
        .pick(c.user.id, Some(id.as_str()).filter(|s| *s != "-"))?;
    let mut out = v.summary();
    out["tools"] = Value::Array(v.tools.clone());
    Ok(Json(out))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct CallBody {
    /// Viewer id; may be left out when one viewer is connected.
    #[serde(default)]
    viewer: Option<String>,
    tool: String,
    #[serde(default)]
    arguments: Value,
}

/// `POST /viewers/call`: run one tool in a viewer and return its MCP
/// result.
#[utoipa::path(
    post,
    path = "/api/v1/viewers/call",
    tag = "viewers",
    summary = "Run one tool in one of your viewers; the reply is the tool's MCP result",
    request_body = CallBody,
    responses(
        (status = 200, description = "The MCP result (content, isError)"),
        (status = 404, description = "No such viewer or tool", body = ErrorBody),
        (status = 409, description = "Several viewers: say which", body = ErrorBody),
        (status = 502, description = "The viewer disconnected", body = ErrorBody),
        (status = 504, description = "The viewer did not answer in time", body = ErrorBody)
    )
)]
pub(crate) async fn call(
    State(st): St,
    c: Caller,
    Json(b): Json<CallBody>,
) -> ApiResult<Json<Value>> {
    let v = st.viewers.pick(c.user.id, b.viewer.as_deref())?;
    let args = if b.arguments.is_null() {
        json!({})
    } else {
        b.arguments
    };
    Ok(Json(v.call(&b.tool, args).await?))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct OpenBody {
    #[serde(default)]
    viewer: Option<String>,
    project: String,
    slide: String,
    /// `[x0, y0, x1, y1]` in level-0 slide pixels.
    #[serde(default)]
    region: Option<Vec<f64>>,
}

/// `POST /viewers/open`: open a project's slide on this server in a
/// viewer, at a region if given.
#[utoipa::path(
    post,
    path = "/api/v1/viewers/open",
    tag = "viewers",
    summary = "Open one of this server's slides in your viewer, optionally at a region",
    request_body = OpenBody,
    responses(
        (status = 200, description = "The last step's MCP result"),
        (status = 404, description = "No viewer, or no such project or slide", body = ErrorBody),
        (status = 409, description = "Several viewers: say which", body = ErrorBody)
    )
)]
pub(crate) async fn open(
    State(st): St,
    c: Caller,
    Json(b): Json<OpenBody>,
) -> ApiResult<Json<Value>> {
    let region = match b.region {
        None => None,
        Some(r) if r.len() == 4 => Some(r),
        Some(_) => return Err(ApiError::bad("region must be [x0, y0, x1, y1]")),
    };
    let v = st.viewers.pick(c.user.id, b.viewer.as_deref())?;
    let server = if v.server_url.is_empty() {
        st.config().name.clone()
    } else {
        v.server_url.clone()
    };
    let mut steps = vec![
        (
            "server_open_project",
            json!({ "server": server, "project": b.project }),
        ),
        ("project_open_slide", json!({ "slide": b.slide })),
    ];
    if let Some(r) = region {
        steps.push(("view_set", json!({ "region": r })));
    }
    let mut last = Value::Null;
    for (tool, args) in steps {
        last = v.call(tool, args).await?;
        if last["isError"] == true {
            return Ok(Json(last));
        }
    }
    Ok(Json(last))
}
