//! One HTTP call, on the desktop and in the browser.
//!
//! The desktop uses ureq (blocking, rustls, the system's trust store). The
//! browser build uses the page's own `XMLHttpRequest`, so requests go to
//! the server the page came from, with the browser's session cookie and
//! never a token in Rust's hands. Store calls there are synchronous for
//! now, as they are on the desktop's UI thread; tiles, the bulk of the
//! traffic, are fetched asynchronously by the viewer (see
//! [`crate::HttpSource::tile_url`]).

use patina_core::{PatinaError, Result};
use serde_json::Value;

use crate::http_err;
use crate::store::ConnectOptions;

/// Biggest reply read (a slide's annotations can be large).
#[cfg(not(target_arch = "wasm32"))]
const MAX_BODY: u64 = 1 << 30;

/// The header browsers cannot send cross-site without the server's
/// consent, which the server requires on cookie-authenticated writes.
pub const CSRF_HEADER: &str = "x-patina-csrf";

/// Response header carrying the fingerprint of stored detections bytes even
/// when the response body was re-encoded in compact `format=4` form (#753).
pub const FINGERPRINT_HEADER: &str = "x-patina-fingerprint";

/// Response header carrying how many bytes the body is once unpacked, which
/// Content-Length doesn't say of a compressed one: for a page to show how far
/// a long download is.
pub const BYTES_HEADER: &str = "x-patina-bytes";

/// A reply: status, content type and body.
pub struct Reply {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

/// Turn a non-2xx reply into the error the server meant.
pub fn status_error(status: u16, body: &str) -> PatinaError {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let msg = v["message"]
        .as_str()
        .map_or_else(|| body.trim().to_owned(), str::to_owned);
    match status {
        400 | 413 | 422 => PatinaError::Invalid(msg),
        401 => PatinaError::Unauthorized(msg),
        403 => PatinaError::Forbidden(msg),
        404 => PatinaError::NotFound(msg),
        409 => PatinaError::Conflict {
            expected: v["expected"].as_u64().unwrap_or(0),
            actual: v["actual"].as_u64().unwrap_or(0),
        },
        501 => PatinaError::Unsupported(msg),
        // Too many failed sign-ins: the message says how long to wait.
        429 => PatinaError::Backend(msg),
        _ => PatinaError::Backend(format!("server answered {status}: {msg}")),
    }
}

/// Makes HTTP calls. Cheap to clone.
#[derive(Clone)]
pub struct Agent {
    #[cfg(not(target_arch = "wasm32"))]
    inner: ureq::Agent,
}

impl Agent {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(opts: &ConnectOptions) -> Result<Self> {
        use std::sync::Arc;
        use ureq::tls::{Certificate, RootCerts, TlsConfig};
        let roots =
            match &opts.ca_pem {
                Some(pem) => RootCerts::new_with_certs(&[Certificate::from_pem(pem)
                    .map_err(|e| http_err(format!("CA certificate: {e}")))?]),
                None => RootCerts::PlatformVerifier,
            };
        // ring rather than aws-lc-rs: it builds everywhere without cmake or NASM.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = TlsConfig::builder()
            .root_certs(roots)
            .unversioned_rustls_crypto_provider(provider)
            .build();
        Ok(Self {
            inner: ureq::Agent::config_builder()
                .timeout_global(Some(std::time::Duration::from_secs(60)))
                .http_status_as_error(false)
                .tls_config(tls)
                .build()
                .into(),
        })
    }

    /// In the browser the page's origin and its certificate checks apply.
    #[cfg(target_arch = "wasm32")]
    pub fn new(_opts: &ConnectOptions) -> Result<Self> {
        Ok(Self {})
    }

    /// One call. `token` is sent as a bearer token when non-empty; `body`
    /// is sent with `content_type`. Non-2xx replies become errors.
    pub fn call(
        &self,
        method: &str,
        url: &str,
        token: Option<&str>,
        body: Option<&[u8]>,
        content_type: &str,
    ) -> Result<Reply> {
        let token = token.filter(|t| !t.is_empty());
        let r = self.send(method, url, token, body, content_type)?;
        if !(200..300).contains(&r.status) {
            return Err(status_error(r.status, &String::from_utf8_lossy(&r.body)));
        }
        Ok(r)
    }

    /// [`Agent::call`] without blocking the browser's page: there it is a
    /// `fetch`, except inside [`blocking`] (code that waits for the reply
    /// on the page's thread), where it stays a synchronous request. Native
    /// builds just call.
    pub async fn call_async(
        &self,
        method: &str,
        url: &str,
        token: Option<&str>,
        body: Option<Vec<u8>>,
        content_type: &str,
    ) -> Result<Reply> {
        #[cfg(target_arch = "wasm32")]
        if BLOCKING.get() == 0 {
            let token = token.filter(|t| !t.is_empty());
            let r = fetch_reply(method, url, token, body.as_deref(), content_type).await?;
            if !(200..300).contains(&r.status) {
                return Err(status_error(r.status, &String::from_utf8_lossy(&r.body)));
            }
            return Ok(r);
        }
        self.call(method, url, token, body.as_deref(), content_type)
    }

    /// One call whose reply is returned whatever its status, for
    /// protocols with their own error bodies (OAuth).
    pub fn call_any(
        &self,
        method: &str,
        url: &str,
        body: Option<&[u8]>,
        content_type: &str,
    ) -> Result<Reply> {
        self.send(method, url, None, body, content_type)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn send(
        &self,
        method: &str,
        url: &str,
        token: Option<&str>,
        body: Option<&[u8]>,
        content_type: &str,
    ) -> Result<Reply> {
        let auth = token.map(|t| format!("Bearer {t}"));
        let agent = &self.inner;
        macro_rules! with_auth {
            ($req:expr) => {{
                let r = $req;
                match &auth {
                    Some(a) => r.header("Authorization", a),
                    None => r,
                }
            }};
        }
        let body = body.unwrap_or_default();
        let resp = match method {
            "GET" => with_auth!(agent.get(url)).call(),
            "DELETE" => with_auth!(agent.delete(url)).call(),
            "POST" => with_auth!(agent.post(url))
                .content_type(content_type)
                .send(body),
            "PUT" => with_auth!(agent.put(url))
                .content_type(content_type)
                .send(body),
            "PATCH" => with_auth!(agent.patch(url))
                .content_type(content_type)
                .send(body),
            m => return Err(http_err(format!("unknown method {m}"))),
        };
        let mut resp = resp.map_err(http_err)?;
        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let body = resp
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map_err(http_err)?;
        Ok(Reply {
            status,
            content_type,
            body,
        })
    }

    /// A synchronous `XMLHttpRequest`. Binary replies come through the
    /// `x-user-defined` charset, the one way a synchronous request on a
    /// page can read bytes.
    #[cfg(target_arch = "wasm32")]
    fn send(
        &self,
        method: &str,
        url: &str,
        token: Option<&str>,
        body: Option<&[u8]>,
        content_type: &str,
    ) -> Result<Reply> {
        if method == "GET" && DEFER.get() > 0 {
            return deferred_get(url, token);
        }
        if let Some(left) = PARTING.get() {
            return send_parting(method, url, token, body, content_type, left);
        }
        let js = |e: wasm_bindgen::JsValue| http_err(format!("{e:?}"));
        let xhr = web_sys::XmlHttpRequest::new().map_err(js)?;
        xhr.open_with_async(method, url, false).map_err(js)?;
        xhr.override_mime_type("text/plain; charset=x-user-defined")
            .map_err(js)?;
        if let Some(t) = token {
            xhr.set_request_header("Authorization", &format!("Bearer {t}"))
                .map_err(js)?;
        }
        xhr.set_request_header(CSRF_HEADER, "1").map_err(js)?;
        match body {
            Some(b) => {
                xhr.set_request_header("Content-Type", content_type)
                    .map_err(js)?;
                let arr = js_sys::Uint8Array::from(b);
                xhr.send_with_opt_buffer_source(Some(&arr)).map_err(js)?;
            }
            None => xhr.send().map_err(js)?,
        }
        let status = xhr.status().map_err(js)?;
        if status == 0 {
            return Err(http_err(format!("could not reach {url}")));
        }
        let text = xhr.response_text().map_err(js)?.unwrap_or_default();
        let body = text.encode_utf16().map(|u| (u & 0xff) as u8).collect();
        Ok(Reply {
            status,
            content_type: xhr.get_response_header("content-type").ok().flatten(),
            body,
        })
    }
}

#[cfg(target_arch = "wasm32")]
thread_local! {
    static BLOCKING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static DEFER: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Replies fetched for a deferred step, by URL and token, kept until
    /// [`forget`] so each retry of the step finds them all again.
    static FETCHED: std::cell::RefCell<std::collections::HashMap<String, std::result::Result<Reply, String>>> =
        Default::default();
    static IN_FLIGHT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Inside [`parting`].
    static PARTING: std::cell::Cell<Option<Parting>> = const { std::cell::Cell::new(None) };
    /// A GET in the current deferred run had to be fetched first.
    static MISSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What a GET answers, inside [`deferring`], while its reply is on its way.
pub const WAITING: &str = "waiting for the server";

/// Run `f`, a step that would wait on the page's thread for its GETs (a
/// command that opens a project or a slide), without waiting: each GET
/// whose reply is not here yet is started as a `fetch` and fails with
/// [`WAITING`]. Returns `f`'s result and whether any GET missed; the caller
/// runs the step again once [`in_flight`] is 0, and calls [`forget`] when
/// a run had no misses. Other methods are sent as usual, so a step should
/// make its writes after its reads. Elsewhere `f` simply runs.
pub fn deferring<T>(f: impl FnOnce() -> T) -> (T, bool) {
    #[cfg(target_arch = "wasm32")]
    {
        DEFER.set(DEFER.get() + 1);
        MISSED.set(false);
        let out = f();
        DEFER.set(DEFER.get() - 1);
        (out, MISSED.replace(false))
    }
    #[cfg(not(target_arch = "wasm32"))]
    (f(), false)
}

/// GETs started by [`deferring`] that have not answered yet.
pub fn in_flight() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        IN_FLIGHT.get()
    }
    #[cfg(not(target_arch = "wasm32"))]
    0
}

/// Drop the replies kept for a deferred step, once it has run through.
pub fn forget() {
    #[cfg(target_arch = "wasm32")]
    FETCHED.with_borrow_mut(|m| m.clear());
}

#[cfg(target_arch = "wasm32")]
fn deferred_get(url: &str, token: Option<&str>) -> Result<Reply> {
    let key = format!("{}\n{url}", token.unwrap_or_default());
    let had = FETCHED.with_borrow(|m| {
        m.get(&key).map(|r| match r {
            Ok(r) => Ok(Reply {
                status: r.status,
                content_type: r.content_type.clone(),
                body: r.body.clone(),
            }),
            Err(e) => Err(http_err(e.clone())),
        })
    });
    if let Some(r) = had {
        return r;
    }
    MISSED.set(true);
    // Started once: a placeholder marks it as on its way.
    let started = FETCHED.with_borrow(|m| m.contains_key(&format!("…{key}")));
    if !started {
        FETCHED.with_borrow_mut(|m| m.insert(format!("…{key}"), Err(String::new())));
        IN_FLIGHT.set(IN_FLIGHT.get() + 1);
        let (url, token) = (url.to_owned(), token.map(str::to_owned));
        wasm_bindgen_futures::spawn_local(async move {
            let r = fetch_reply("GET", &url, token.as_deref(), None, "")
                .await
                .map_err(|e| e.to_string());
            FETCHED.with_borrow_mut(|m| {
                m.remove(&format!("…{key}"));
                m.insert(key, r);
            });
            IN_FLIGHT.set(IN_FLIGHT.get() - 1);
        });
    }
    Err(PatinaError::Backend(WAITING.into()))
}

/// Run `f`, which waits on the page's thread for calls to finish (a
/// `block_on`): [`Agent::call_async`] inside it makes synchronous requests,
/// as a `fetch` could never finish there.
pub fn blocking<T>(f: impl FnOnce() -> T) -> T {
    #[cfg(target_arch = "wasm32")]
    {
        BLOCKING.set(BLOCKING.get() + 1);
        let out = f();
        BLOCKING.set(BLOCKING.get() - 1);
        out
    }
    #[cfg(not(target_arch = "wasm32"))]
    f()
}

/// What a page that goes away may still send in all: browsers take 64 KiB,
/// and a little is left for what the page itself sends.
#[cfg(target_arch = "wasm32")]
const PARTING_BYTES: usize = 60 * 1024;

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy)]
struct Parting {
    /// Only find out whether it would go.
    try_only: bool,
    left: usize,
    /// Everything so far was sent, or would be.
    whole: bool,
}

/// Run `f`, whose writes are the last of a page that is closed or loaded
/// again. No browser lets such a page wait for an answer, but it carries a
/// small request through after the page is gone, so each write inside is
/// started that way and answers with an error at once. Returns whether all
/// of them were small enough. `try_only`: send nothing, only say that.
#[cfg(target_arch = "wasm32")]
pub fn parting(try_only: bool, f: impl FnOnce()) -> bool {
    PARTING.set(Some(Parting {
        try_only,
        left: PARTING_BYTES,
        whole: true,
    }));
    blocking(f);
    PARTING.take().is_some_and(|p| p.whole)
}

#[cfg(target_arch = "wasm32")]
fn send_parting(
    method: &str,
    url: &str,
    token: Option<&str>,
    body: Option<&[u8]>,
    content_type: &str,
    mut p: Parting,
) -> Result<Reply> {
    let size = body.map_or(0, <[u8]>::len);
    let keepalive = wasm_bindgen::JsValue::from_str("keepalive");
    // An older browser would drop the request with the page.
    let able = js_sys::Reflect::get(&js_sys::global(), &"Request".into())
        .and_then(|r| js_sys::Reflect::get(&r, &"prototype".into()))
        .and_then(|r| js_sys::Reflect::has(&r, &keepalive))
        .unwrap_or(false);
    let goes = able && size <= p.left;
    if goes {
        p.left -= size;
        if !p.try_only {
            let (init, js) = request_init(method, token, body, content_type)?;
            js_sys::Reflect::set(&init, &keepalive, &true.into()).map_err(js)?;
            let window = web_sys::window().ok_or_else(|| http_err("no window"))?;
            let sent = window.fetch_with_str_and_init(url, &init);
            // Nobody is left to hear how it went.
            wasm_bindgen_futures::spawn_local(async move {
                let _ = wasm_bindgen_futures::JsFuture::from(sent).await;
            });
        }
    }
    p.whole &= goes;
    PARTING.set(Some(p));
    Err(http_err("the page is closing"))
}

/// What a `fetch` with the page's cookie is made with, and how its errors
/// read.
#[cfg(target_arch = "wasm32")]
#[allow(clippy::type_complexity)]
fn request_init(
    method: &str,
    token: Option<&str>,
    body: Option<&[u8]>,
    content_type: &str,
) -> Result<(
    web_sys::RequestInit,
    fn(wasm_bindgen::JsValue) -> PatinaError,
)> {
    let js: fn(wasm_bindgen::JsValue) -> PatinaError = |e| http_err(format!("{e:?}"));
    let init = web_sys::RequestInit::new();
    init.set_method(method);
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    let headers = web_sys::Headers::new().map_err(js)?;
    if let Some(t) = token {
        headers
            .set("Authorization", &format!("Bearer {t}"))
            .map_err(js)?;
    }
    headers.set(CSRF_HEADER, "1").map_err(js)?;
    if let Some(b) = body {
        headers.set("Content-Type", content_type).map_err(js)?;
        init.set_body(&js_sys::Uint8Array::from(b));
    }
    init.set_headers(&headers);
    Ok((init, js))
}

/// One call with `fetch`, the page's cookie riding along.
#[cfg(target_arch = "wasm32")]
async fn fetch_reply(
    method: &str,
    url: &str,
    token: Option<&str>,
    body: Option<&[u8]>,
    content_type: &str,
) -> Result<Reply> {
    use wasm_bindgen::JsCast;
    let window = web_sys::window().ok_or_else(|| http_err("no window"))?;
    let (init, js) = request_init(method, token, body, content_type)?;
    let resp = wasm_bindgen_futures::JsFuture::from(window.fetch_with_str_and_init(url, &init))
        .await
        .map_err(|_| http_err(format!("could not reach {url}")))?;
    let resp: web_sys::Response = resp.dyn_into().map_err(js)?;
    let content_type = resp.headers().get("content-type").ok().flatten();
    let buf = wasm_bindgen_futures::JsFuture::from(resp.array_buffer().map_err(js)?)
        .await
        .map_err(js)?;
    Ok(Reply {
        status: resp.status(),
        content_type,
        body: js_sys::Uint8Array::new(&buf).to_vec(),
    })
}

/// The page's origin, such as `https://patina.example.org`: where the
/// browser build's server is.
#[cfg(target_arch = "wasm32")]
pub fn page_origin() -> Option<String> {
    web_sys::window()?.location().origin().ok()
}

/// Fetch `url` asynchronously with the page's cookies: content type and
/// bytes.
#[cfg(target_arch = "wasm32")]
pub async fn fetch_bytes(url: &str) -> Result<(Option<String>, Vec<u8>)> {
    let (ctype, _, bytes) = fetch_bytes_with_header(url, None, |_, _| {}).await?;
    Ok((ctype, bytes))
}

/// Fetch `url` asynchronously with the page's cookies: content type, an
/// optional response header's value, and bytes. `on_read` hears how many
/// bytes have come, and of how many where the server says so.
#[cfg(target_arch = "wasm32")]
pub async fn fetch_bytes_with_header(
    url: &str,
    header: Option<&str>,
    on_read: impl Fn(u64, Option<u64>),
) -> Result<(Option<String>, Option<String>, Vec<u8>)> {
    use wasm_bindgen::JsCast;
    let js = |e: wasm_bindgen::JsValue| http_err(format!("{e:?}"));
    let window = web_sys::window().ok_or_else(|| http_err("no window"))?;
    let init = web_sys::RequestInit::new();
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    let resp = wasm_bindgen_futures::JsFuture::from(window.fetch_with_str_and_init(url, &init))
        .await
        .map_err(js)?;
    let resp: web_sys::Response = resp.dyn_into().map_err(js)?;
    let ctype = resp.headers().get("content-type").ok().flatten();
    let extra = header.and_then(|name| resp.headers().get(name).ok().flatten());
    let bytes = read_body(&resp, on_read).await.map_err(js)?;
    if !resp.ok() {
        return Err(status_error(
            resp.status(),
            &String::from_utf8_lossy(&bytes),
        ));
    }
    Ok((ctype, extra, bytes))
}

/// The bytes of `resp`, as they come.
#[cfg(target_arch = "wasm32")]
async fn read_body(
    resp: &web_sys::Response,
    on_read: impl Fn(u64, Option<u64>),
) -> std::result::Result<Vec<u8>, wasm_bindgen::JsValue> {
    use wasm_bindgen::JsCast;
    let Some(body) = resp.body() else {
        return Ok(Vec::new());
    };
    let header = |name: &str| resp.headers().get(name).ok().flatten();
    // A compressed body's own length is not that of what is read here.
    let total = header(BYTES_HEADER)
        .or_else(|| header("content-length").filter(|_| header("content-encoding").is_none()))
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|n| *n > 0);
    let reader: web_sys::ReadableStreamDefaultReader = body.get_reader().unchecked_into();
    let mut bytes = Vec::new();
    loop {
        let part = wasm_bindgen_futures::JsFuture::from(reader.read()).await?;
        if js_sys::Reflect::get(&part, &"done".into())?.is_truthy() {
            return Ok(bytes);
        }
        let chunk: js_sys::Uint8Array = js_sys::Reflect::get(&part, &"value".into())?.dyn_into()?;
        let from = bytes.len();
        bytes.resize(from + chunk.length() as usize, 0);
        chunk.copy_to(&mut bytes[from..]);
        on_read(bytes.len() as u64, total);
    }
}
