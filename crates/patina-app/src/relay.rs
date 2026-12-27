//! This window in a Patina server's viewer relay, so agents using the
//! server's MCP (`patina-server`) can drive it.
//!
//! Each relay is a thread holding a WebSocket to
//! `/api/v1/viewers/connect`, signed in with the server's token. It says
//! `hello` with the window's MCP tools (the same list `patina --mcp`
//! gives), then runs each `call` the server sends through the same queue
//! as `--mcp`, so it lands in undo and the action log as an agent's, and
//! answers with the MCP result. It reconnects with backoff when the server
//! goes away. See `patina_server::viewers` for the other end.
//!
//! Through a server on another computer the window offers the browser
//! build's tools, which leave out this computer's files (opening files by
//! path, exports), unless the person allows file access for that server.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::Message;
use tungstenite::client::IntoClientRequest;

use crate::automation::Cmd;
use crate::viewer::{AgentSender, Approval, Reply};

/// Where a relay stands, for the window to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Connecting,
    /// In the relay, with the id the server gave this window.
    Connected(String),
    /// Lost or refused; trying again.
    Retrying(String),
}

/// What one relay needs to know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The server, such as `http://127.0.0.1:7272`.
    pub url: String,
    pub token: String,
    /// Offer the tools that reach this computer's files.
    pub files: bool,
    /// The name the server lists the window under.
    pub name: String,
}

/// One running relay. Dropping it stops the thread.
pub struct Relay {
    pub target: Target,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
    last_call: Arc<Mutex<Option<Instant>>>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Relay {
    pub fn status(&self) -> Status {
        self.status.lock().expect("status").clone()
    }

    /// When an agent's call last arrived.
    pub fn last_call(&self) -> Option<Instant> {
        *self.last_call.lock().expect("last call")
    }
}

/// Start a relay for `target`. `commands` is the registry snapshot;
/// `agent` runs commands on the UI thread; `wake` is called after a
/// command is queued (the window repaints).
pub fn spawn(
    target: Target,
    commands: Vec<Value>,
    agent: AgentSender,
    wake: impl Fn() + Send + Sync + 'static,
) -> Relay {
    let stop = Arc::new(AtomicBool::new(false));
    let status = Arc::new(Mutex::new(Status::Connecting));
    let last_call = Arc::new(Mutex::new(None));
    let commands = if target.files {
        commands
    } else {
        commands
            .into_iter()
            .filter(|c| !crate::mcp::DESKTOP_ONLY.contains(&c["id"].as_str().unwrap_or("")))
            .collect()
    };
    let shared = Shared {
        url: target.url.clone(),
        commands: Arc::new(commands),
        agent,
        wake: Arc::new(wake),
        stop: stop.clone(),
        status: status.clone(),
        last_call: last_call.clone(),
    };
    let t = target.clone();
    let _ = std::thread::Builder::new()
        .name("viewer-relay".into())
        .spawn(move || run(t, shared));
    Relay {
        target,
        stop,
        status,
        last_call,
    }
}

#[derive(Clone)]
struct Shared {
    /// The server's address.
    url: String,
    commands: Arc<Vec<Value>>,
    agent: AgentSender,
    wake: Arc<dyn Fn() + Send + Sync>,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
    last_call: Arc<Mutex<Option<Instant>>>,
}

impl Shared {
    fn set(&self, s: Status) {
        *self.status.lock().expect("status") = s;
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Sleep up to `d`, waking early when stopped.
    fn nap(&self, d: Duration) {
        let end = Instant::now() + d;
        while Instant::now() < end && !self.stopped() {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn run(target: Target, sh: Shared) {
    let mut backoff = Duration::from_secs(1);
    while !sh.stopped() {
        sh.set(Status::Connecting);
        let started = Instant::now();
        let err = match session(&target, &sh) {
            Ok(()) => return,
            Err(e) => e,
        };
        if sh.stopped() {
            return;
        }
        // A connection that lasted a while starts the backoff afresh.
        if started.elapsed() > Duration::from_secs(60) {
            backoff = Duration::from_secs(1);
        }
        log::info!(
            "viewer relay to {}: {err}; again in {} s",
            target.url,
            backoff.as_secs()
        );
        sh.set(Status::Retrying(err));
        sh.nap(backoff);
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

pub(crate) trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

pub(crate) type Socket = tungstenite::WebSocket<Box<dyn Stream>>;

/// One connection, until it fails (Err) or the relay is stopped (Ok).
fn session(target: &Target, sh: &Shared) -> Result<(), String> {
    let mut ws = connect(&target.url, "/api/v1/viewers/connect", &target.token)?;
    let tools = crate::mcp::tools(&sh.commands);
    let hello = json!({
        "type": "hello",
        "name": target.name,
        "kind": "desktop",
        "version": env!("CARGO_PKG_VERSION"),
        "server": target.url,
        "tools": tools,
    });
    send(&mut ws, &hello)?;
    let (results_tx, results) = channel::<Value>();
    loop {
        if sh.stopped() {
            let _ = ws.close(None);
            let _ = ws.flush();
            return Ok(());
        }
        while let Ok(r) = results.try_recv() {
            send(&mut ws, &r)?;
        }
        match ws.read() {
            Ok(Message::Text(t)) => on_message(t.as_str(), sh, &results_tx),
            Ok(Message::Close(f)) => {
                return Err(f.map_or_else(
                    || "the server closed the connection".to_owned(),
                    |f| format!("the server closed the connection: {}", f.reason),
                ));
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if would_block(&e) => {
                // Pongs and replies waiting to go out.
                match ws.flush() {
                    Ok(()) => {}
                    Err(tungstenite::Error::Io(e)) if would_block(&e) => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

pub(crate) fn would_block(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    )
}

fn send(ws: &mut Socket, v: &Value) -> Result<(), String> {
    ws.send(Message::text(v.to_string()))
        .map_err(|e| e.to_string())
}

fn on_message(text: &str, sh: &Shared, results: &Sender<Value>) {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return;
    };
    match v["type"].as_str() {
        Some("welcome") => {
            let id = v["id"].as_str().unwrap_or("").to_owned();
            log::info!("in the viewer relay as {id}");
            sh.set(Status::Connected(id));
        }
        Some("call") => {
            *sh.last_call.lock().expect("last call") = Some(Instant::now());
            let (id, sh, results) = (v["id"].clone(), sh.clone(), results.clone());
            // Each call waits for the UI thread on its own thread, so the
            // socket keeps answering pings meanwhile.
            std::thread::spawn(move || {
                let tool = v["tool"].as_str().unwrap_or("");
                // The server says so of an AI connection it has approved.
                let from = match v["ai"].as_i64() {
                    Some(id) => Approval::Server(sh.url.clone(), id),
                    None => Approval::None,
                };
                let result = call(tool, &v["arguments"], from, &sh);
                let _ = results.send(json!({ "type": "result", "id": id, "result": result }));
            });
        }
        // Someone saved a slide's annotations or detections: live sync
        // looks now rather than at its next check.
        Some("changed") => {
            if let (Some(what), Some(p), Some(s)) = (
                v["what"].as_str(),
                v["project"].as_str(),
                v["slide"].as_str(),
            ) {
                crate::project::note_changed(crate::project::Changed {
                    what: what.to_owned(),
                    project: p.to_owned(),
                    slide: s.to_owned(),
                    fingerprint: v["fingerprint"].as_str().map(str::to_owned),
                });
                (sh.wake)();
            }
        }
        _ => {}
    }
}

/// Run one tool on the UI thread and return its MCP result.
fn call(tool: &str, args: &Value, from: Approval, sh: &Shared) -> Value {
    let err = |m: String| json!({ "content": [{ "type": "text", "text": m }], "isError": true });
    let cmd: Cmd = match crate::mcp::to_cmd(tool, args, &sh.commands) {
        Ok(c) => c,
        Err(e) => return err(e),
    };
    let (tx, rx): (Sender<String>, Receiver<String>) = channel();
    if sh.agent.send((cmd, Some(Reply::new(tx, from)))).is_err() {
        return err("the window has closed".into());
    }
    (sh.wake)();
    match rx.recv() {
        Ok(reply) => crate::mcp::call_result(tool, &reply),
        Err(_) => err("the window has closed".into()),
    }
}

/// A WebSocket to `path` on the server at `url`, over TLS for `https://`.
/// Reads give up after a tenth of a second ([`would_block`]).
pub(crate) fn connect(url: &str, path: &str, token: &str) -> Result<Socket, String> {
    let (tls, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(format!("{url}: not an http or https address"));
    };
    let (authority, base) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].trim_end_matches('/')),
        None => (rest, ""),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || authority.starts_with('[') => match p.parse() {
            Ok(p) => (h, p),
            Err(_) => (authority, if tls { 443 } else { 80 }),
        },
        _ => (authority, if tls { 443 } else { 80 }),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let ws_url = format!(
        "{}://{authority}{base}{path}",
        if tls { "wss" } else { "ws" }
    );
    let mut req = ws_url
        .as_str()
        .into_client_request()
        .map_err(|e| e.to_string())?;
    req.headers_mut().insert(
        "authorization",
        format!("Bearer {token}")
            .parse()
            .map_err(|_| "the token is not a valid header".to_owned())?,
    );
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("{host}: {e}"))?
        .next()
        .ok_or_else(|| format!("{host}: no address"))?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
        .map_err(|e| format!("{authority}: {e}"))?;
    tcp.set_nodelay(true).ok();
    // A handle kept to change the read timeout after the handshake.
    let tcp_handle = tcp.try_clone().map_err(|e| e.to_string())?;
    let stream: Box<dyn Stream> = if tls {
        Box::new(tls_stream(host, tcp)?)
    } else {
        Box::new(tcp)
    };
    let tcp = tcp_handle;
    // Blocking for the handshake, then short reads so the loop can send.
    tcp.set_read_timeout(Some(Duration::from_secs(10))).ok();
    let (ws, _) = tungstenite::client(req, stream).map_err(|e| match e {
        tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r)) => {
            let body = r
                .body()
                .as_ref()
                .and_then(|b| serde_json::from_slice::<Value>(b).ok())
                .and_then(|v| v["message"].as_str().map(str::to_owned));
            match body {
                Some(m) => format!("{} ({})", m, r.status()),
                None => format!("refused ({})", r.status()),
            }
        }
        e => e.to_string(),
    })?;
    tcp.set_read_timeout(Some(Duration::from_millis(100))).ok();
    Ok(ws)
}

fn tls_stream(
    host: &str,
    tcp: TcpStream,
) -> Result<rustls::StreamOwned<rustls::ClientConnection, TcpStream>, String> {
    // ring, as patina-remote uses: no cmake or NASM to build.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone())
        .map_err(|e| format!("certificates: {e}"))?;
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    let name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .map_err(|e| format!("{host}: {e}"))?;
    let conn = rustls::ClientConnection::new(Arc::new(config), name).map_err(|e| e.to_string())?;
    Ok(rustls::StreamOwned::new(conn, tcp))
}

/// The relays this window keeps: one per server it should join.
#[derive(Default)]
pub struct Relays {
    list: Vec<Relay>,
}

impl Relays {
    /// Keep exactly one relay for each of `wanted`: start the missing,
    /// stop the rest.
    pub fn sync(
        &mut self,
        wanted: Vec<Target>,
        commands: impl FnOnce() -> Vec<Value>,
        agent: &AgentSender,
        ctx: &egui::Context,
    ) {
        self.list.retain(|r| wanted.contains(&r.target));
        let missing: Vec<Target> = wanted
            .into_iter()
            .filter(|t| !self.list.iter().any(|r| &r.target == t))
            .collect();
        if missing.is_empty() {
            return;
        }
        let commands = commands();
        for t in missing {
            let ctx = ctx.clone();
            self.list
                .push(spawn(t, commands.clone(), agent.clone(), move || {
                    ctx.request_repaint()
                }));
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Relay> {
        self.list.iter()
    }

    /// Whether an agent's call arrived in the last few seconds.
    pub fn busy(&self) -> bool {
        self.list.iter().any(|r| {
            r.last_call()
                .is_some_and(|t| t.elapsed() < Duration::from_secs(5))
        })
    }
}
