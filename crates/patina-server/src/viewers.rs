//! The viewer relay: open Patina windows and browser tabs that agents can
//! drive through this server's `/mcp`.
//!
//! A window opens a WebSocket to `/api/v1/viewers/connect`, signed in like
//! any other client, and sends `hello` with its name and the MCP tools it
//! offers (the same list `patina --mcp` gives). The server keeps it in
//! memory; several copies of the server tell each other of theirs
//! ([`crate::other_copies`]). `viewer_call` on `/mcp` (or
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
//! * server to window: `welcome` (with the viewer's id), `call`, and
//!   `changed` (`{what, project, slide, ...}`, sent to everyone who can
//!   see the project after a slide's annotations (`revision`) or
//!   detections (`fingerprint`) are saved, so open windows pick them up).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc, oneshot};

use crate::agents::Ai;
use crate::docs::ShortTerm;
use crate::error::{ApiError, ApiResult, ErrorBody};
use crate::other_copies::{Ask, Card, OtherCopies};
use crate::server::{Caller, Server};
use crate::sync::Locked;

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

/// How long `start_viewer` waits for the window it opened to join.
pub const START_WAIT: Duration = Duration::from_secs(30);

/// Every connected viewer.
pub struct Viewers {
    list: Mutex<Vec<Arc<Viewer>>>,
    next: AtomicU64,
    /// The Patina program, on the desktop app's own server (`patina
    /// serve` with the app's data folder): agents may open a window.
    launcher: Mutex<Option<PathBuf>>,
    /// Woken when a viewer joins.
    joined: tokio::sync::Notify,
    /// One launch at a time.
    launching: tokio::sync::Mutex<()>,
    /// The other copies of this server, if there may be any.
    pub(crate) others: Option<Arc<OtherCopies>>,
}

/// A viewer, wherever it is connected.
pub(crate) enum Window {
    Here(Arc<Viewer>),
    /// To another copy of the server.
    There(Card),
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
#[derive(Debug, Serialize, Deserialize)]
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
    /// Run `tool` in the window and return its MCP result. `ai` is the
    /// approved AI connection asking, which the window holds the call to.
    pub(crate) async fn call(
        &self,
        tool: &str,
        arguments: Value,
        ai: Option<Ai>,
    ) -> Result<Value, CallError> {
        if !self.tools.iter().any(|t| t["name"] == tool) {
            return Err(CallError::UnknownTool(tool.to_owned()));
        }
        let _slot = self.slots.try_acquire().map_err(|_| CallError::Busy)?;
        let id = self.next_call.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        self.pending.locked().insert(id, tx);
        let msg = json!({ "type": "call", "id": id, "tool": tool, "arguments": arguments, "ai": ai.map(|a| a.0) });
        if self.tx.send(Message::Text(msg.to_string().into())).is_err() {
            self.pending.locked().remove(&id);
            return Err(CallError::Disconnected);
        }
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(_)) => Err(CallError::Disconnected),
            Err(_) => {
                self.pending.locked().remove(&id);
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
            "state": *self.state.locked(),
        })
    }

    fn answer(&self, id: u64, result: Value) {
        if let Some(tx) = self.pending.locked().remove(&id) {
            let _ = tx.send(result);
        }
    }
}

impl Window {
    fn id(&self) -> &str {
        match self {
            Self::Here(v) => &v.id,
            Self::There(c) => &c.id,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Here(v) => &v.name,
            Self::There(c) => &c.name,
        }
    }

    fn since(&self) -> &str {
        match self {
            Self::Here(v) => &v.since,
            Self::There(c) => &c.since,
        }
    }

    fn server_url(&self) -> &str {
        match self {
            Self::Here(v) => &v.server_url,
            Self::There(c) => &c.server_url,
        }
    }

    /// What `list_viewers` shows.
    fn summary(&self) -> Value {
        match self {
            Self::Here(v) => v.summary(),
            Self::There(c) => c.summary.clone(),
        }
    }

    /// The MCP tools it offers.
    async fn tools(&self, st: &Arc<Server>) -> Result<Value, CallError> {
        match self {
            Self::Here(v) => Ok(Value::Array(v.tools.clone())),
            Self::There(c) => ask(st, c, Ask::Tools).await,
        }
    }

    /// [`Viewer::call`].
    async fn call(
        &self,
        st: &Arc<Server>,
        tool: &str,
        arguments: Value,
        ai: Option<Ai>,
    ) -> Result<Value, CallError> {
        match self {
            Self::Here(v) => v.call(tool, arguments, ai).await,
            Self::There(c) => {
                let what = Ask::Call {
                    tool: tool.to_owned(),
                    arguments,
                    ai: ai.map(|a| a.0),
                };
                ask(st, c, what).await
            }
        }
    }
}

async fn ask(st: &Arc<Server>, card: &Card, what: Ask) -> Result<Value, CallError> {
    match &st.viewers.others {
        Some(o) => o.ask(st, card, what).await,
        None => Err(CallError::Disconnected),
    }
}

impl Viewers {
    pub(crate) fn new(short_term: ShortTerm) -> Self {
        Self {
            list: Mutex::default(),
            next: AtomicU64::new(0),
            launcher: Mutex::default(),
            joined: tokio::sync::Notify::new(),
            launching: tokio::sync::Mutex::default(),
            others: OtherCopies::new(short_term).map(Arc::new),
        }
    }

    /// Every viewer connected to this copy of the server.
    pub(crate) fn here(&self) -> Vec<Arc<Viewer>> {
        self.list.locked().clone()
    }

    /// The user's viewers on every copy of the server, oldest first.
    pub(crate) async fn everywhere(&self, user: i64) -> ApiResult<Vec<Window>> {
        let mut all: Vec<Window> = self.of(user).into_iter().map(Window::Here).collect();
        if let Some(others) = &self.others {
            let away = others.windows().await?.into_iter();
            all.extend(away.filter(|c| c.user == user).map(Window::There));
            all.sort_by(|a, b| (a.since(), a.id()).cmp(&(b.since(), b.id())));
        }
        Ok(all)
    }

    /// Send `msg` to every viewer connected here whose user `may` says so,
    /// without waiting for an answer (`changed` notes).
    pub fn broadcast(&self, may: impl Fn(i64) -> bool, msg: &Value) {
        let text = msg.to_string();
        for v in self.list.locked().iter() {
            if may(v.user) {
                let _ = v.tx.send(Message::Text(text.clone().into()));
            }
        }
    }

    /// Everyone with a viewer connected here, each once.
    pub fn users(&self) -> std::collections::HashSet<i64> {
        self.list.locked().iter().map(|v| v.user).collect()
    }

    /// The user's viewers on this copy of the server, oldest first.
    pub fn of(&self, user: i64) -> Vec<Arc<Viewer>> {
        self.list
            .locked()
            .iter()
            .filter(|v| v.user == user)
            .cloned()
            .collect()
    }

    /// The user's viewer `id`, or their only one when `id` is `None`.
    pub(crate) async fn pick(&self, user: i64, id: Option<&str>) -> ApiResult<Window> {
        let mine = self.everywhere(user).await?;
        match id.filter(|s| !s.is_empty()) {
            Some(id) => mine.into_iter().find(|v| v.id() == id).ok_or_else(|| {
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
                            .map(|v| format!("{} ({})", v.id(), v.name()))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )),
            },
        }
    }

    fn add(&self, v: Arc<Viewer>) {
        self.list.locked().push(v);
        self.joined.notify_waiters();
    }

    /// Let agents open Patina windows by running `exe` (no arguments).
    pub fn set_launcher(&self, exe: Option<PathBuf>) {
        *self.launcher.locked() = exe;
    }

    fn launcher(&self) -> Option<PathBuf> {
        self.launcher.locked().clone()
    }

    fn remove(&self, id: &str) {
        self.list.locked().retain(|v| v.id != id);
    }
}

/// Whether `c` may have this server open a Patina window: the desktop
/// app's own server, for its own account.
fn may_launch(st: &Server, c: &Caller) -> bool {
    st.viewers.launcher().is_some()
        && st.config().single_user.as_deref() == Some(c.user.login.as_str())
}

/// The caller's viewer, opening Patina first when none is connected,
/// no viewer was named, and this server may open one.
async fn pick_or_start(st: &Server, c: &Caller, id: Option<&str>) -> ApiResult<Window> {
    let named = id.is_some_and(|s| !s.is_empty());
    if !named && st.viewers.of(c.user.id).is_empty() && may_launch(st, c) {
        return start_for(st, c, START_WAIT)
            .await
            .map(|(v, _)| Window::Here(v));
    }
    st.viewers.pick(c.user.id, id).await
}

/// The caller's first viewer, opening Patina and waiting up to `wait` for
/// its window to join when none is connected. The bool: opened now.
async fn start_for(st: &Server, c: &Caller, wait: Duration) -> ApiResult<(Arc<Viewer>, bool)> {
    if let Some(v) = st.viewers.of(c.user.id).into_iter().next() {
        return Ok((v, false));
    }
    if st.config().single_user.as_deref() != Some(c.user.login.as_str()) {
        return Err(ApiError::forbidden(
            "only the desktop app's own server can open Patina, for its own account; \
             open Patina yourself",
        ));
    }
    let Some(exe) = st.viewers.launcher() else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "this server can't open Patina windows (it isn't the desktop app's own server); \
             open Patina yourself",
        ));
    };
    let _one = st.viewers.launching.lock().await;
    let deadline = Instant::now() + wait;
    let mut opened = false;
    loop {
        let joined = st.viewers.joined.notified();
        tokio::pin!(joined);
        joined.as_mut().enable();
        if let Some(v) = st.viewers.of(c.user.id).into_iter().next() {
            return Ok((v, opened));
        }
        if !opened {
            launch(&exe)?;
            st.audit(&c.user, "viewer-start", None, None, json!({}))
                .await;
            opened = true;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || tokio::time::timeout(left, joined).await.is_err() {
            return Err(ApiError::new(
                StatusCode::GATEWAY_TIMEOUT,
                format!(
                    "Patina was opened but no window joined within {} s; it may still be \
                     starting (try list_viewers again), or \"Let AI agents drive this window\" \
                     is off in its Settings",
                    wait.as_secs()
                ),
            ));
        }
    }
}

/// Run the Patina program as its own process, with no terminal.
fn launch(exe: &std::path::Path) -> ApiResult<()> {
    let mut cmd = std::process::Command::new(exe);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    crate::local::detach(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| {
        log::error!("could not open {}: {e}", exe.display());
        ApiError::internal(format!("could not open Patina: {e}"))
    })?;
    log::info!("opened Patina for an agent ({})", exe.display());
    // Reap it when it quits.
    std::thread::spawn(move || child.wait());
    Ok(())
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
    if st.db.is_guest(c.user.id).await? {
        return Err(ApiError::forbidden("guests cannot connect a viewer"));
    }
    if st.viewers.everywhere(c.user.id).await?.len() >= MAX_PER_USER {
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
pub(crate) fn same_origin(h: &HeaderMap) -> bool {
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
        // Other copies count their own.
        id: match &st.viewers.others {
            Some(_) => format!("v{}", crate::jobs::short_random()),
            None => format!("v{n}"),
        },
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
    if let Some(others) = &st.viewers.others {
        others.keep_card(&st, &viewer, true).await;
        others.look(&st);
    }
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
                let still = matches!(st.db.user_for_token(&token_hash).await, Ok(Some(u)) if u.id == user);
                alive = still
                    && last_heard.elapsed() < IDLE
                    && sock.send(Message::Ping(Vec::new().into())).await.is_ok();
            }
        }
    }
    st.viewers.remove(&viewer.id);
    // Waiting calls learn the viewer is gone.
    viewer.pending.locked().clear();
    if let Some(others) = &st.viewers.others {
        others.drop_card(&viewer.id).await;
    }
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
        Some("state") => *viewer.state.locked() = v["state"].clone(),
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
pub(crate) async fn list(State(st): St, c: Caller) -> ApiResult<Json<Value>> {
    let mine = st.viewers.everywhere(c.user.id).await?;
    let v: Vec<Value> = mine.iter().map(Window::summary).collect();
    Ok(Json(json!({ "viewers": v })))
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
        .pick(c.user.id, Some(id.as_str()).filter(|s| *s != "-"))
        .await?;
    let mut out = v.summary();
    out["tools"] = v.tools(&st).await?;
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
    ai: Option<Extension<Ai>>,
    Json(b): Json<CallBody>,
) -> ApiResult<Json<Value>> {
    let v = pick_or_start(&st, &c, b.viewer.as_deref()).await?;
    let args = if b.arguments.is_null() {
        json!({})
    } else {
        b.arguments
    };
    Ok(Json(v.call(&st, &b.tool, args, ai.map(|a| a.0)).await?))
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
    ai: Option<Extension<Ai>>,
    Json(b): Json<OpenBody>,
) -> ApiResult<Json<Value>> {
    let region = match b.region {
        None => None,
        Some(r) if r.len() == 4 => Some(r),
        Some(_) => return Err(ApiError::bad("region must be [x0, y0, x1, y1]")),
    };
    let v = pick_or_start(&st, &c, b.viewer.as_deref()).await?;
    let server = if v.server_url().is_empty() {
        st.config().name.clone()
    } else {
        v.server_url().to_owned()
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
        last = v.call(&st, tool, args, ai.as_ref().map(|a| a.0)).await?;
        // With Follow off the window stays on its slide (`moved: false`), and
        // the steps after would be about that one.
        if last["isError"] == true || last["structuredContent"]["moved"] == false {
            return Ok(Json(last));
        }
    }
    Ok(Json(last))
}

#[derive(Deserialize, Default, utoipa::ToSchema)]
#[schema(as = ViewerStart)]
pub(crate) struct StartBody {
    /// Seconds to wait for the window to join (default 30, at most 60).
    #[serde(default)]
    wait_secs: Option<u64>,
}

/// `POST /viewers/start`: open Patina on this computer when none of the
/// caller's windows is connected, and wait for it to join.
#[utoipa::path(
    post,
    path = "/api/v1/viewers/start",
    tag = "viewers",
    summary = "Open a Patina window on this computer if none of yours is connected (the desktop app's own server only)",
    request_body = StartBody,
    responses(
        (status = 200, description = "{\"viewer\": {...}, \"started\": bool}"),
        (status = 403, description = "Not the desktop app's own server's account", body = ErrorBody),
        (status = 409, description = "This server can't open windows", body = ErrorBody),
        (status = 504, description = "Opened, but no window joined in time", body = ErrorBody)
    )
)]
pub(crate) async fn start(
    State(st): St,
    c: Caller,
    body: Option<Json<StartBody>>,
) -> ApiResult<Json<Value>> {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    let wait = Duration::from_secs(b.wait_secs.unwrap_or(START_WAIT.as_secs()).clamp(1, 60));
    let (v, started) = start_for(&st, &c, wait).await?;
    Ok(Json(json!({ "viewer": v.summary(), "started": started })))
}
