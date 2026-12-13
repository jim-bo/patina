//! Single sign-on from the desktop app and from tools with no browser.
//!
//! Both end with an ordinary Patina token from the server; the identity
//! provider is only ever talked to by the server (see `patina-server`'s
//! `sso` module).
//!
//! * [`BrowserSignIn`]: the system browser and a loopback redirect with
//!   PKCE (RFC 8252). The app listens on `127.0.0.1` at a free port, opens
//!   [`BrowserSignIn::url`] in the browser, and [`BrowserSignIn::finish`]
//!   waits for the browser to come back with a one-time code.
//! * [`DeviceSignIn`]: a device code from the server (RFC 8628). The tool
//!   shows a short code and a web address; the person signs in there from
//!   any browser, and [`DeviceSignIn::poll`] picks up the token.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use base64::Engine;
use patina_core::{PatinaError, Result};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::http::Agent;
use crate::store::{ConnectOptions, ServerStore, client_name, seg};

/// The loopback path the server sends the browser back to.
const CALLBACK_PATH: &str = "/patina-sign-in";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

fn random_b64(n: usize) -> Result<String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|e| PatinaError::Backend(format!("random: {e}")))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b))
}

fn s256(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn form(pairs: &[(&str, &str)]) -> Vec<u8> {
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={}", seg(v)))
        .collect::<Vec<_>>()
        .join("&")
        .into_bytes()
}

/// Decode one `application/x-www-form-urlencoded` value.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => match u8::from_str_radix(&s[i + 1..i + 3], 16) {
                Ok(v) => {
                    out.push(v);
                    i += 2;
                }
                Err(_) => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (unescape(k) == key).then(|| unescape(v))
    })
}

/// An OAuth error reply: its `error` code, and the error to report.
fn oauth_error(status: u16, body: &[u8]) -> (String, PatinaError) {
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let code = v["error"].as_str().unwrap_or_default().to_owned();
    let msg = v["error_description"]
        .as_str()
        .or(v["message"].as_str())
        .unwrap_or(&code)
        .to_owned();
    let err = match code.as_str() {
        "invalid_grant" | "access_denied" | "expired_token" => PatinaError::Unauthorized(msg),
        "" => crate::http::status_error(status, &String::from_utf8_lossy(body)),
        _ => PatinaError::Backend(msg),
    };
    (code, err)
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: String,
}

/// Ask `POST /api/v1/auth/token` for a token: the token, or the OAuth
/// error code and the error.
fn request_token(
    base: &str,
    agent: &Agent,
    pairs: &[(&str, &str)],
) -> Result<std::result::Result<String, (String, PatinaError)>> {
    let r = agent.call_any(
        "POST",
        &format!("{base}/api/v1/auth/token"),
        Some(&form(pairs)),
        "application/x-www-form-urlencoded",
    )?;
    if !(200..300).contains(&r.status) {
        return Ok(Err(oauth_error(r.status, &r.body)));
    }
    let t: TokenReply = serde_json::from_slice(&r.body)
        .map_err(|e| PatinaError::Backend(format!("unexpected reply: {e}")))?;
    Ok(Ok(t.access_token))
}

/// Sign in through the system browser. Make one with
/// [`BrowserSignIn::start`], open [`BrowserSignIn::url`], then call
/// [`BrowserSignIn::finish`] on a worker thread.
pub struct BrowserSignIn {
    /// The address to open in the system browser.
    pub url: String,
    base: String,
    opts: ConnectOptions,
    listener: TcpListener,
    redirect_uri: String,
    verifier: String,
    state: String,
}

fn page(title: &str, text: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{title} · Patina</title>\
<style>body{{margin:0;background:#16191d;color:#e8eaed;font:15px/1.5 system-ui,sans-serif}}\
main{{max-width:440px;margin:14vh auto;padding:24px 28px;background:#1e2228;border:1px solid #2b3038;border-radius:9px}}\
h1{{font-size:19px;margin:0 0 12px}}p{{color:#aeb4bc}}</style></head>\
<body><main><h1>{title}</h1><p>{text}</p></main></body></html>"
    )
}

fn respond(mut s: &TcpStream, status: &str, html: &str) {
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    let _ = s.flush();
}

/// The request line's target, such as `/patina-sign-in?code=...`.
fn read_target(s: &mut TcpStream) -> Option<String> {
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 16 << 10 {
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let text = String::from_utf8_lossy(&buf);
    let line = text.lines().next()?;
    let mut parts = line.split(' ');
    (parts.next()? == "GET").then_some(())?;
    parts.next().map(str::to_owned)
}

impl BrowserSignIn {
    /// Listen on a loopback port and make the server's sign-in address for
    /// `provider` (an id from [`crate::store::ServerInfo::providers`]).
    pub fn start(server: &str, provider: &str, opts: &ConnectOptions) -> Result<Self> {
        let base = server.trim_end_matches('/').to_owned();
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let redirect_uri = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");
        let verifier = random_b64(32)?;
        let state = random_b64(16)?;
        let url = format!(
            "{base}/api/v1/auth/oidc/{}/authorize?redirect_uri={}&code_challenge={}&code_challenge_method=S256&state={}&client={}",
            seg(provider),
            seg(&redirect_uri),
            s256(&verifier),
            state,
            seg(&client_name()),
        );
        Ok(Self {
            url,
            base,
            opts: opts.clone(),
            listener,
            redirect_uri,
            verifier,
            state,
        })
    }

    /// Wait up to `timeout` for the browser to come back, exchange the
    /// one-time code for a token and connect. Blocks.
    pub fn finish(self, timeout: Duration) -> Result<ServerStore> {
        self.listener.set_nonblocking(true)?;
        let deadline = Instant::now() + timeout;
        loop {
            let mut stream = match self.listener.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() > deadline {
                        return Err(PatinaError::Unauthorized(
                            "the sign-in in the browser was not finished in time".into(),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let _ = stream.set_nonblocking(false);
            let Some(target) = read_target(&mut stream) else {
                continue;
            };
            let (path, query) = target.split_once('?').unwrap_or((&target, ""));
            if path != CALLBACK_PATH {
                respond(&stream, "404 Not Found", "");
                continue;
            }
            if query_param(query, "state").as_deref() != Some(self.state.as_str()) {
                // Not the answer to this sign-in: someone else's link.
                respond(
                    &stream,
                    "400 Bad Request",
                    &page(
                        "Sign-in failed",
                        "This answer does not belong to the sign-in Patina started. Start again from Patina.",
                    ),
                );
                return Err(PatinaError::Unauthorized(
                    "the browser came back with an answer for another sign-in".into(),
                ));
            }
            if let Some(err) = query_param(query, "error") {
                let why = query_param(query, "error_description").unwrap_or(err);
                respond(
                    &stream,
                    "200 OK",
                    &page("Sign-in failed", &html_escape(&why)),
                );
                return Err(PatinaError::Unauthorized(why));
            }
            let Some(code) = query_param(query, "code") else {
                respond(
                    &stream,
                    "400 Bad Request",
                    &page("Sign-in failed", "No code."),
                );
                return Err(PatinaError::Unauthorized("the server sent no code".into()));
            };
            let agent = Agent::new(&self.opts)?;
            let result = request_token(
                &self.base,
                &agent,
                &[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("code_verifier", &self.verifier),
                    ("redirect_uri", &self.redirect_uri),
                ],
            )
            .and_then(|r| r.map_err(|(_, e)| e))
            .and_then(|t| ServerStore::with_token(&self.base, &t, &self.opts));
            match &result {
                Ok(s) => respond(
                    &stream,
                    "200 OK",
                    &page(
                        "Signed in",
                        &format!(
                            "Patina is signed in as {}. You can close this tab.",
                            html_escape(s.login_name())
                        ),
                    ),
                ),
                Err(e) => respond(
                    &stream,
                    "200 OK",
                    &page("Sign-in failed", &html_escape(&e.to_string())),
                ),
            }
            return result;
        }
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Sign in with a code typed into a browser anywhere: for tools with no
/// browser of their own (`--headless`, SSH sessions, agents).
pub struct DeviceSignIn {
    /// The code to show the person, such as `BCDF-GHJK`.
    pub user_code: String,
    /// Where they type it.
    pub verification_uri: String,
    /// The same with the code filled in.
    pub verification_uri_complete: String,
    /// Seconds until the code expires.
    pub expires_in: u64,
    device_code: String,
    interval: u64,
    base: String,
    opts: ConnectOptions,
    agent: Agent,
}

#[derive(Deserialize)]
struct DeviceReply {
    device_code: String,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: String,
    expires_in: u64,
    interval: u64,
}

impl DeviceSignIn {
    /// Ask the server for a device code. `client` names the tool on the
    /// approval page.
    pub fn start(server: &str, client: &str, opts: &ConnectOptions) -> Result<Self> {
        let base = server.trim_end_matches('/').to_owned();
        let agent = Agent::new(opts)?;
        let client = if client.is_empty() {
            client_name()
        } else {
            client.to_owned()
        };
        let r = agent.call_any(
            "POST",
            &format!("{base}/api/v1/auth/device"),
            Some(&form(&[("client", &client)])),
            "application/x-www-form-urlencoded",
        )?;
        if !(200..300).contains(&r.status) {
            return Err(oauth_error(r.status, &r.body).1);
        }
        let d: DeviceReply = serde_json::from_slice(&r.body)
            .map_err(|e| PatinaError::Backend(format!("unexpected reply: {e}")))?;
        Ok(Self {
            user_code: d.user_code,
            verification_uri: d.verification_uri,
            verification_uri_complete: d.verification_uri_complete,
            expires_in: d.expires_in,
            device_code: d.device_code,
            interval: d.interval.max(1),
            base,
            opts: opts.clone(),
            agent,
        })
    }

    /// Seconds to wait between polls.
    pub fn interval(&self) -> Duration {
        Duration::from_secs(self.interval)
    }

    /// Ask once: `Some` once the person has approved, `None` while
    /// waiting, an error if they refused or the code expired.
    pub fn poll(&mut self) -> Result<Option<ServerStore>> {
        let r = request_token(
            &self.base,
            &self.agent,
            &[
                ("grant_type", DEVICE_GRANT),
                ("device_code", &self.device_code),
            ],
        )?;
        match r {
            Ok(t) => ServerStore::with_token(&self.base, &t, &self.opts).map(Some),
            Err((code, _)) if code == "authorization_pending" => Ok(None),
            Err((code, _)) if code == "slow_down" => {
                self.interval += 5;
                Ok(None)
            }
            Err((_, e)) => Err(e),
        }
    }

    /// Poll until approved, refused or expired. Blocks.
    pub fn wait(mut self) -> Result<ServerStore> {
        let deadline = Instant::now() + Duration::from_secs(self.expires_in);
        loop {
            if let Some(s) = self.poll()? {
                return Ok(s);
            }
            if Instant::now() > deadline {
                return Err(PatinaError::Unauthorized(
                    "the sign-in code expired before it was used".into(),
                ));
            }
            std::thread::sleep(self.interval());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_are_decoded() {
        let q = "code=a%2Bb&state=x+y&error_description=bad%20thing";
        assert_eq!(query_param(q, "code").as_deref(), Some("a+b"));
        assert_eq!(query_param(q, "state").as_deref(), Some("x y"));
        assert_eq!(
            query_param(q, "error_description").as_deref(),
            Some("bad thing")
        );
        assert_eq!(query_param(q, "none"), None);
        assert_eq!(unescape("100%"), "100%");
    }

    #[test]
    fn start_listens_on_loopback_with_pkce() {
        let s =
            BrowserSignIn::start("http://127.0.0.1:1/", "kc", &ConnectOptions::default()).unwrap();
        assert!(s.redirect_uri.starts_with("http://127.0.0.1:"));
        assert!(
            s.url
                .starts_with("http://127.0.0.1:1/api/v1/auth/oidc/kc/authorize?")
        );
        assert!(
            s.url
                .contains(&format!("code_challenge={}", s256(&s.verifier)))
        );
        assert!(s.url.contains("code_challenge_method=S256"));
        assert_eq!(s.verifier.len(), 43);
    }
}
