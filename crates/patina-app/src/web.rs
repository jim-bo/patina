//! The browser build's entry point, and how scripts and agents in the page
//! reach the viewer.
//!
//! * [`start`] runs the viewer on the page's `<canvas id="patina">`. Every
//!   slide comes from the server the page was loaded from, signed in with
//!   its HttpOnly session cookie, so page code never holds a credential.
//! * The functions exported here back `window.patina` (see
//!   `web/patina.js`): the tool list and `call`, which runs a tool on the
//!   UI thread exactly as `patina --mcp` does, so a call lands in the undo
//!   history and the action log as an agent's.
//! * `web/patina.js` registers each tool with WebMCP
//!   (`document.modelContext.registerTool`) when the browser has it, and
//!   keeps an accessible DOM layer (commands as real buttons, a live status
//!   region) in step with the viewer, since the canvas itself is opaque to
//!   screen readers.

use std::cell::RefCell;
use std::sync::mpsc::TryRecvError;

use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::automation::Cmd;
use crate::{AgentSender, StartOptions, ViewerApp};

/// Longest a call may take before the page gives up on it.
const CALL_TIMEOUT_MS: f64 = 120_000.0;

struct Bridge {
    tx: AgentSender,
    ctx: egui::Context,
    tools: Vec<Value>,
    page: crate::PageState,
}

thread_local! {
    static BRIDGE: RefCell<Option<Bridge>> = const { RefCell::new(None) };
    static RUNNER: RefCell<Option<eframe::WebRunner>> = const { RefCell::new(None) };
    /// The tab in the server's viewer relay, as `patina.js` reports it:
    /// `off`, `connecting`, `connected <id>`, `busy <ms>`, `retrying <why>`.
    static RELAY: RefCell<String> = RefCell::new("off".into());
}

/// Ask `patina.js` to join (or leave) the server's viewer relay.
pub(crate) fn set_relay(on: bool) {
    let Some(w) = web_sys::window() else { return };
    let init = web_sys::CustomEventInit::new();
    let detail = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&detail, &"on".into(), &JsValue::from_bool(on));
    init.set_detail(&detail);
    if let Ok(ev) = web_sys::CustomEvent::new_with_event_init_dict("patina-relay", &init) {
        let _ = w.dispatch_event(&ev);
    }
    if on {
        RELAY.with(|r| *r.borrow_mut() = "connecting".into());
    }
}

/// Tell the page that `patina_page_state` changed, with a
/// `patina-change` event on `window`, so it need not poll. The event fires
/// after the frame (from a timer), never inside it: listeners read the page
/// state straight away, and one change per frame is plenty.
pub(crate) fn page_changed() {
    thread_local! {
        static FIRE: js_sys::Function = js_sys::Function::new_no_args(
            "window.__patinaChangeQueued = false; dispatchEvent(new Event('patina-change'));",
        );
    }
    let Some(w) = web_sys::window() else { return };
    // The flag lives on window so the timer's JS can clear it.
    let queued = js_sys::Reflect::get(&w, &"__patinaChangeQueued".into())
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if queued {
        return;
    }
    let _ = js_sys::Reflect::set(&w, &"__patinaChangeQueued".into(), &JsValue::TRUE);
    FIRE.with(|f| {
        let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(f, 0);
    });
}

/// Where the tab stands in the relay.
pub(crate) fn relay_status() -> String {
    RELAY.with(|r| r.borrow().clone())
}

/// `patina.js` reports the relay's state; the viewer shows it.
#[wasm_bindgen]
pub fn patina_relay_status(status: String) {
    RELAY.with(|r| *r.borrow_mut() = status);
    BRIDGE.with(|b| {
        if let Some(b) = b.borrow().as_ref() {
            b.ctx.request_repaint();
        }
    });
}

/// The page heard that `what` of a slide was saved, by another window or a
/// job: the viewer looks if it shows that slide. `fingerprint` is that of
/// the cells stored now.
#[wasm_bindgen]
pub fn patina_saved_elsewhere(
    project: String,
    slide: String,
    what: String,
    fingerprint: Option<String>,
) {
    crate::project::note_changed(crate::project::Changed {
        what,
        project,
        slide,
        fingerprint,
    });
    BRIDGE.with(|b| {
        if let Some(b) = b.borrow().as_ref() {
            b.ctx.request_repaint();
        }
    });
}

/// Do something with the viewer between two frames; `None` when it isn't
/// running.
fn with_app<T>(f: impl FnOnce(&mut ViewerApp) -> T) -> Option<T> {
    let runner = RUNNER.with(|r| r.borrow().clone())?;
    BRIDGE.with(|b| b.borrow().is_some()).then_some(())?;
    let mut app = runner.app_mut::<ViewerApp>()?;
    Some(f(&mut app))
}

/// Whether the page can go away now without losing a change: all are saved,
/// or [`patina_leave`] can send what isn't.
#[wasm_bindgen]
pub fn patina_may_leave() -> bool {
    with_app(|app| app.send_unsaved(true)).unwrap_or(true)
}

/// The page goes away: send off the changes that are not saved yet.
#[wasm_bindgen]
pub fn patina_leave() {
    with_app(|app| app.send_unsaved(false));
}

/// The page is out of sight, where no frame saves what was just changed.
#[wasm_bindgen]
pub fn patina_save_now() {
    with_app(ViewerApp::save_now);
}

/// Start the viewer on `<canvas id="patina">`. Called by `main`.
pub fn start() {
    console_error_panic_hook::set_once();
    let _ = console_log::init_with_level(log::Level::Info);
    wasm_bindgen_futures::spawn_local(async {
        let Some(canvas) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id("patina"))
            .and_then(|e| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlCanvasElement>(e).ok())
        else {
            log::error!("no <canvas id=\"patina\"> on the page");
            return;
        };
        // `<canvas data-shell="html">`: the page draws the menus and panels.
        let shell = canvas.get_attribute("data-shell").as_deref() == Some("html");
        keep_the_cursor(&canvas);
        keep_in_bounds(&canvas);
        let runner = eframe::WebRunner::new();
        RUNNER.with(|r| *r.borrow_mut() = Some(runner.clone()));
        let result = runner
            .start(
                canvas,
                eframe::WebOptions::default(),
                Box::new(move |cc| {
                    let mut app = ViewerApp::new(
                        cc,
                        StartOptions {
                            panels_collapsed: true,
                            agents_ask: true,
                            attended: true,
                            shell,
                            ..StartOptions::default()
                        },
                    );
                    let tx = app.agent_channel();
                    let page = app.page_state();
                    let tools = crate::mcp::web_tools(&app.registry_snapshot());
                    BRIDGE.with(|b| {
                        *b.borrow_mut() = Some(Bridge {
                            tx,
                            ctx: cc.egui_ctx.clone(),
                            tools,
                            page,
                        });
                    });
                    Ok(Box::new(app))
                }),
            )
            .await;
        match result {
            Ok(()) => announce_ready(),
            Err(e) => {
                log::error!("Patina could not start: {e:?}");
                show_failure(&format!("{e:?}"));
            }
        }
    });
}

/// The largest side of a picture the viewer asks the graphics card for
/// (wgpu's default limit). A larger canvas is an error that ends the viewer.
const LARGEST: f64 = 8192.0;

/// The most a canvas may measure, in CSS pixels, at this pixel ratio.
fn largest_css(dpr: f64) -> f64 {
    // A pixel less, for sizes that are rounded up.
    ((LARGEST - 1.0) / dpr.max(0.1)).floor()
}

/// Keep the canvas within its window and within what can be drawn, whatever
/// the page's styles say. A canvas no style sizes is as large as its pixels,
/// so each time they are fitted to it on a dense screen it would grow.
fn keep_in_bounds(canvas: &web_sys::HtmlCanvasElement) {
    use wasm_bindgen::JsCast;
    let bound = |canvas: &web_sys::HtmlCanvasElement| {
        let Some(w) = web_sys::window() else { return };
        let most = largest_css(w.device_pixel_ratio());
        let style = canvas.style();
        let _ = style.set_property("max-width", &format!("min(100vw, {most}px)"));
        let _ = style.set_property("max-height", &format!("min(100vh, {most}px)"));
    };
    bound(canvas);
    // The pixel ratio changes with the browser's zoom and the screen.
    let canvas = canvas.clone();
    let on_resize = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(move || bound(&canvas));
    if let Some(w) = web_sys::window() {
        let _ = w.add_event_listener_with_callback("resize", on_resize.as_ref().unchecked_ref());
    }
    on_resize.forget();
}

/// eframe takes the focus as it starts. Whoever is typing in the page around
/// the viewer keeps it: nothing beside the canvas can be focused in that
/// moment. Call it right before the start.
fn keep_the_cursor(canvas: &web_sys::HtmlCanvasElement) {
    let focused = canvas
        .owner_document()
        .and_then(|d| d.active_element())
        .filter(|e| e.tag_name() != "BODY" && !e.is_same_node(Some(canvas)));
    let Some(parent) = canvas.parent_element() else {
        return;
    };
    if focused.is_none_or(|e| parent.contains(Some(&e))) || parent.has_attribute("inert") {
        return;
    }
    let _ = parent.set_attribute("inert", "");
    // This runs once the start waits for the first time, after it took the
    // focus.
    wasm_bindgen_futures::spawn_local(async move {
        let _ = parent.remove_attribute("inert");
    });
}

/// Keep the canvas's pixels at its CSS size times the device pixel ratio.
/// eframe sizes them from `devicePixelContentBoxSize`, which some browsers
/// (Chromium's phone emulation, at least) report in CSS pixels on a
/// high-density screen: egui then lays out a 412-pixel-wide phone as 157
/// points, with huge text and touches landing in the wrong place. Checked
/// every frame; it only writes when the two disagree, so the canvas is not
/// cleared in a loop.
pub(crate) fn fit_backing_store(ctx: &egui::Context) {
    use wasm_bindgen::JsCast;
    let Some(w) = web_sys::window() else { return };
    let dpr = w.device_pixel_ratio();
    if dpr <= 1.01 {
        return;
    }
    let Some(c) = w
        .document()
        .and_then(|d| d.get_element_by_id("patina"))
        .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
    else {
        return;
    };
    let (cw, ch) = (f64::from(c.client_width()), f64::from(c.client_height()));
    if cw <= 0.0 || ch <= 0.0 {
        return;
    }
    let want = ((cw * dpr).round() as u32, (ch * dpr).round() as u32);
    // Within a pixel or two of rounding: as eframe meant.
    let close = |a: u32, b: u32| a.abs_diff(b) <= 2;
    if !close(c.width(), want.0) || !close(c.height(), want.1) {
        if f64::from(c.width()) > cw * 1.01 {
            // eframe already scaled it (a resize under way): leave it.
            return;
        }
        c.set_width(want.0);
        c.set_height(want.1);
        ctx.request_repaint();
    }
}

/// Tell `patina.js` the viewer is running.
fn announce_ready() {
    if let Some(w) = web_sys::window()
        && let Ok(ev) = web_sys::Event::new("patina-ready")
    {
        let _ = w.dispatch_event(&ev);
    }
}

/// Replace the loading message with why it failed (no WebGL, say).
fn show_failure(why: &str) {
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("patina-loading"))
    {
        el.set_text_content(Some(&format!(
            "Patina could not start in this browser: {why}"
        )));
    }
}

/// Wait `ms` milliseconds without blocking the page.
async fn sleep(ms: i32) {
    let p = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(w) = web_sys::window() {
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(p).await;
}

fn now_ms() -> f64 {
    js_sys::Date::now()
}

/// True once the viewer is running and `patina_tools` and `patina_call`
/// answer.
#[wasm_bindgen]
pub fn patina_is_ready() -> bool {
    BRIDGE.with(|b| b.borrow().is_some())
}

/// How to use the tools, for an agent: the same instructions `patina
/// --mcp` gives.
#[wasm_bindgen]
pub fn patina_instructions() -> String {
    crate::mcp::INSTRUCTIONS.to_owned()
}

/// What is open and what each command can do now, as JSON text:
/// `{"place": {server, project, slide, slide_name, view: [x, y, zoom]},
/// "commands": [{id, reason, on}]}`. `reason` says why a command cannot
/// run (null when it can); `on` is set for toggles. Cheap: the UI thread
/// keeps it current, so the page may read it often.
#[wasm_bindgen]
pub fn patina_page_state() -> String {
    BRIDGE.with(|b| {
        b.borrow()
            .as_ref()
            .and_then(|b| b.page.lock().ok().map(|p| p.clone()))
            .unwrap_or_default()
    })
}

/// The tools, as an MCP `tools/list` array (JSON text). Each also carries
/// `command` (the registry id) and `menu`.
#[wasm_bindgen]
pub fn patina_tools() -> String {
    BRIDGE.with(|b| {
        let tools = b
            .borrow()
            .as_ref()
            .map(|b| b.tools.clone())
            .unwrap_or_default();
        Value::Array(tools).to_string()
    })
}

/// Run a tool with JSON arguments; resolves to an MCP `tools/call` result
/// (JSON text): `content`, `structuredContent` for objects, `isError` when
/// the command failed.
#[wasm_bindgen]
pub async fn patina_call(name: String, args_json: String) -> Result<String, JsValue> {
    let args: Value = if args_json.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&args_json).map_err(|e| JsValue::from_str(&e.to_string()))?
    };
    let (tx, tools) = BRIDGE.with(|b| {
        b.borrow()
            .as_ref()
            .map(|b| (b.tx.clone(), b.tools.clone()))
            .ok_or_else(|| JsValue::from_str("Patina is still starting"))
    })?;
    if !tools.iter().any(|t| t["name"] == name.as_str()) {
        let r = json!({ "content": [{ "type": "text", "text": format!("unknown tool {name}") }], "isError": true });
        return Ok(r.to_string());
    }
    let commands: Vec<Value> = tools
        .iter()
        .filter_map(|t| t["command"].as_str())
        .map(|id| json!({ "id": id }))
        .collect();
    let cmd = match crate::mcp::to_cmd(&name, &args, &commands) {
        Ok(c) => c,
        Err(e) => {
            let r = json!({ "content": [{ "type": "text", "text": e }], "isError": true });
            return Ok(r.to_string());
        }
    };
    send(&name, tx, cmd).await
}

/// Run registry command `id` (`objects.select`, not a tool name) as the
/// person: the page's own controls (the HTML shell) call this, so what they
/// do is recorded as the person's and may do what only a person does, such
/// as reviewing an agent's finding. Agents call [`patina_call`].
#[wasm_bindgen]
pub async fn patina_act(id: String, args_json: String) -> Result<String, JsValue> {
    let args: Value = if args_json.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&args_json).map_err(|e| JsValue::from_str(&e.to_string()))?
    };
    let tx = BRIDGE.with(|b| {
        b.borrow()
            .as_ref()
            .map(|b| b.tx.clone())
            .ok_or_else(|| JsValue::from_str("Patina is still starting"))
    })?;
    let name = id.replace(['.', '-'], "_");
    send(&name, tx, Cmd::RunAsPerson(id, args)).await
}

/// Queue `cmd` for the viewer and wait for its reply, as an MCP result.
async fn send(name: &str, tx: AgentSender, cmd: Cmd) -> Result<String, JsValue> {
    let (rtx, rrx) = std::sync::mpsc::channel();
    tx.send((cmd, Some(rtx.into())))
        .map_err(|_| JsValue::from_str("the viewer has closed"))?;
    BRIDGE.with(|b| {
        if let Some(b) = b.borrow().as_ref() {
            b.ctx.request_repaint();
        }
    });
    let started = now_ms();
    loop {
        match rrx.try_recv() {
            Ok(reply) => return Ok(crate::mcp::call_result(name, &reply).to_string()),
            Err(TryRecvError::Disconnected) => {
                return Err(JsValue::from_str("the viewer has closed"));
            }
            Err(TryRecvError::Empty) => {}
        }
        if now_ms() - started > CALL_TIMEOUT_MS {
            return Err(JsValue::from_str(&format!("{name} took too long")));
        }
        sleep(16).await;
    }
}
