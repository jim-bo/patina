//! The sign-in broker: the server's own small OAuth endpoints in front of
//! the identity providers in [`crate::oidc`].
//!
//! * Desktop app: `GET /api/v1/auth/oidc/{provider}/authorize` with a
//!   loopback `redirect_uri` (`http://127.0.0.1:PORT/...`), a PKCE
//!   `code_challenge` (S256) and a `state`. After the provider's sign-in the
//!   server redirects to the loopback address with a one-time code (60
//!   seconds, single use), which the app exchanges at `POST
//!   /api/v1/auth/token` with its PKCE verifier for a Patina token
//!   (RFC 8252, RFC 7636).
//! * Browser build: the same authorize URL with no `redirect_uri`; the
//!   server sets the HttpOnly session cookie and sends the page to `/`
//!   (the backend-for-frontend pattern of RFC 10017).
//! * Headless tools: `POST /api/v1/auth/device` issues a device code and a
//!   user code; the person opens `/device` in any browser, checks the
//!   request, and signs in with a provider or a password; the tool polls
//!   `POST /api/v1/auth/token` (RFC 8628). The identity provider only ever
//!   sees an ordinary browser sign-in, so a hospital that blocks the
//!   provider's own device-code flow is not affected.
//!
//! Every token issued is an ordinary Patina session token (12 hours idle,
//! 7 days at most), so permissions, revocation and audit are unchanged.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{ConnectInfo, FromRequestParts, Path as UrlPath, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Form, Json};
use base64::Engine;
use openidconnect::url::Url;
use patina_core::PatinaError;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::auth;
use crate::db::User;
use crate::docs::{ShortTerm, now_ms};
use crate::oidc::{self, Identity, Provider, ProviderInfo};
use crate::server::Server;
use crate::site::esc;

/// A one-time code handed to the desktop app lives this long.
const CODE_SECS: u64 = 60;
/// Time to finish signing in at the provider, and to approve a device.
const PENDING_SECS: u64 = 600;
/// Seconds between a device's polls.
const POLL_SECS: u64 = 5;
/// The grant type of RFC 8628.
pub const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// Ties the provider's answer to the browser that started the sign-in, so
/// nobody can hand someone else a link that signs them in as the sender.
const BIND_COOKIE: &str = "patina_sso";
const BIND_PATH: &str = "/api/v1/auth/oidc";
/// Letters for user codes: no vowels (no words), nothing easily confused.
const USER_CODE_LETTERS: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";

#[derive(Clone, Serialize, Deserialize)]
enum Target {
    Desktop {
        redirect_uri: String,
        state: String,
        challenge: String,
        client: String,
    },
    Browser {
        client: String,
        /// Where to go once signed in: a path on this server.
        next: String,
    },
    Device {
        user_code: String,
    },
}

/// A sign-in on its way to the provider and back.
#[derive(Clone, Serialize, Deserialize)]
struct Pending {
    provider: String,
    callback: String,
    nonce: String,
    verifier: String,
    /// The hash of what the browser that started it holds in its cookie.
    binding: String,
    target: Target,
}

#[derive(Serialize, Deserialize)]
struct Issued {
    user: i64,
    challenge: String,
    redirect_uri: String,
    client: String,
    provider: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum DeviceStatus {
    Waiting,
    Approved(i64),
    Denied,
}

#[derive(Clone, Serialize, Deserialize)]
struct Device {
    client: String,
    ip: Option<String>,
    asked_at: String,
    status: DeviceStatus,
    /// In milliseconds since 1970.
    last_poll: Option<i64>,
    interval: u64,
}

/// Sign-ins in progress, by the hash of the state sent to the provider.
const PENDING: &str = "sign_in";
/// One-time codes for the desktop app, by hash.
const CODES: &str = "sign_in_code";
/// Device requests, by the device code's hash.
const DEVICES: &str = "device";
/// User code to device code hash.
const USER_CODES: &str = "device_user_code";

const PENDING_LASTS: Duration = Duration::from_secs(PENDING_SECS);

/// The broker's state: providers, and the short-lived codes. The codes are
/// where every copy of the server finds them, because the provider may send
/// the browser back to another copy.
pub struct Broker {
    providers: Vec<Arc<Provider>>,
    codes: ShortTerm,
}

impl Broker {
    pub fn new(cfg: &oidc::AuthConfig, codes: ShortTerm) -> Result<Self, String> {
        let mut providers: Vec<Arc<Provider>> = Vec::new();
        for p in &cfg.oidc {
            oidc::check_rules(p)?;
            if providers.iter().any(|q| q.cfg.id == p.id) {
                return Err(format!("two providers are called {}", p.id));
            }
            providers.push(Arc::new(Provider::new(p.clone())?));
        }
        Ok(Self { providers, codes })
    }

    /// The device request that shows `user_code`.
    async fn device(&self, user_code: &str) -> patina_core::Result<Option<Device>> {
        match self.codes.get::<String>(USER_CODES, user_code).await? {
            Some(key) => self.codes.get(DEVICES, &key).await,
            None => Ok(None),
        }
    }

    /// Settle the device request that shows `user_code`, once. `None` if
    /// there is none, or it was settled before.
    async fn settle(
        &self,
        user_code: &str,
        status: DeviceStatus,
    ) -> patina_core::Result<Option<Device>> {
        let Some(key) = self.codes.take::<String>(USER_CODES, user_code).await? else {
            return Ok(None);
        };
        self.codes
            .change(DEVICES, &key, None, |d: &mut Option<Device>| {
                let d = d.as_mut().filter(|d| d.status == DeviceStatus::Waiting)?;
                d.status = status;
                Some(d.clone())
            })
            .await
    }

    pub fn providers(&self) -> Vec<ProviderInfo> {
        self.providers.iter().map(|p| p.info()).collect()
    }

    fn provider(&self, id: &str) -> Option<Arc<Provider>> {
        self.providers.iter().find(|p| p.cfg.id == id).cloned()
    }
}

/// The caller's address, when the server was started with connection
/// info (it is, outside some tests).
pub struct Peer(pub Option<SocketAddr>);

impl<S: Send + Sync> FromRequestParts<S> for Peer {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(Peer(
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|c| c.0),
        ))
    }
}

type St = State<Arc<Server>>;

// ---- small helpers ----

/// The page when the database does not answer.
fn no_records(st: &Server, e: &PatinaError) -> Response {
    log::error!("sign-in: {e}");
    failed(
        st,
        StatusCode::INTERNAL_SERVER_ERROR,
        "The server could not keep this sign-in. Try again.",
    )
}

/// A short page in the site's frame (`message.html`): the deployer's
/// header, notice, footer and stylesheet, with the site's CSP.
fn page(st: &Server, status: StatusCode, title: &str, body: &str) -> Response {
    crate::site::message(st, status, title, body)
}

fn failed(st: &Server, status: StatusCode, message: &str) -> Response {
    page(
        st,
        status,
        "Sign-in failed",
        &format!(
            "<p class=\"error\">{}</p><p>Close this tab and try again from Patina.</p>",
            esc(message)
        ),
    )
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .find_map(|c| {
            let (k, v) = c.trim().split_once('=')?;
            (k == name).then_some(v)
        })
}

fn bind_cookie(st: &Server, value: Option<&str>) -> String {
    let secure = if st.config().sessions.secure {
        "; Secure"
    } else {
        ""
    };
    let (v, age) = match value {
        Some(v) => (v, PENDING_SECS),
        None => ("", 0),
    };
    format!("{BIND_COOKIE}={v}; Path={BIND_PATH}; HttpOnly; SameSite=Lax; Max-Age={age}{secure}")
}

/// Which provider the browser's session came through, and the provider's
/// own session (`PROVIDER.SESSION`), kept beside the session cookie so that
/// signing out can end both.
const PROVIDER_COOKIE: &str = "patina_sso_session";

fn provider_cookie(st: &Server, value: Option<&str>) -> String {
    let p = &st.config().sessions;
    let secure = if p.secure { "; Secure" } else { "" };
    let (v, age) = value.map_or(("", 0), |v| (v, p.max_secs));
    format!("{PROVIDER_COOKIE}={v}; Path=/; HttpOnly; SameSite=Strict; Max-Age={age}{secure}")
}

/// What the cookie says after a sign-in through `provider`, if signing out
/// is to go on to it.
fn provider_session(provider: &Provider, id: &Identity) -> Option<String> {
    let plain = |s: &&str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    let session = id.session.as_deref().filter(plain).unwrap_or_default();
    (!provider.cfg.signed_out_url.is_empty()).then(|| format!("{}.{session}", provider.cfg.id))
}

/// Signing out of a session that began at a provider: where the browser
/// goes on to, to end the provider's session too, and the cookie to clear.
pub(crate) async fn sign_out(st: &Server, headers: &HeaderMap) -> (Option<String>, Option<String>) {
    let Some(left) = cookie(headers, PROVIDER_COOKIE) else {
        return (None, None);
    };
    let to = async {
        let (id, session) = left.split_once('.')?;
        let (provider, session) = (st.sso.provider(id)?, session.to_owned());
        match blocking(move || provider.sign_out(&session)).await {
            Ok(url) => url,
            Err(e) => {
                log::warn!("signing out at {id}: {e}");
                None
            }
        }
    };
    (to.await, Some(provider_cookie(st, None)))
}

fn redirect(to: &str, cookies: &[String]) -> Response {
    let mut r = (
        StatusCode::FOUND,
        [
            (header::LOCATION, to.to_owned()),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
    )
        .into_response();
    for c in cookies {
        if let Ok(v) = c.parse() {
            r.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    r
}

/// Where people reach this server: the configured public URL, or the
/// request's own host.
fn public_base(st: &Server, headers: &HeaderMap) -> String {
    if let Some(u) = &st.config().public_url {
        return u.trim_end_matches('/').to_owned();
    }
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("127.0.0.1");
    let scheme = if st.config().sessions.secure {
        "https"
    } else {
        "http"
    };
    format!("{scheme}://{host}")
}

/// RFC 8252 loopback redirects only: plain HTTP to 127.0.0.1 or [::1] on
/// an explicit port. `localhost` is refused (it can resolve elsewhere).
pub fn check_loopback(uri: &str) -> Result<Url, String> {
    let u = Url::parse(uri).map_err(|e| format!("redirect_uri: {e}"))?;
    let host_ok = matches!(
        u.host(),
        Some(openidconnect::url::Host::Ipv4(ip)) if ip.is_loopback()
    ) || matches!(u.host(), Some(openidconnect::url::Host::Ipv6(ip)) if ip.is_loopback());
    if u.scheme() != "http" || !host_ok || u.port().is_none() || u.fragment().is_some() {
        return Err(
            "the desktop app must use a loopback redirect such as http://127.0.0.1:PORT/".into(),
        );
    }
    Ok(u)
}

/// The PKCE S256 transform.
pub fn s256(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn new_user_code() -> Result<String, PatinaError> {
    let mut out = String::with_capacity(9);
    while out.len() < 9 {
        let mut b = [0u8; 16];
        getrandom::fill(&mut b).map_err(|e| PatinaError::Backend(format!("random: {e}")))?;
        // 240 is a multiple of 20: no letter is likelier than another.
        for x in b.into_iter().filter(|x| *x < 240) {
            if out.len() == 4 {
                out.push('-');
            }
            if out.len() < 9 {
                out.push(USER_CODE_LETTERS[(x % 20) as usize] as char);
            }
        }
    }
    Ok(out)
}

/// A typed user code as stored: upper case, `XXXX-XXXX`.
pub fn normalise_user_code(s: &str) -> String {
    let l: String = s
        .chars()
        .map(|c| c.to_ascii_uppercase())
        .filter(|c| USER_CODE_LETTERS.contains(&(*c as u8)))
        .collect();
    if l.len() == 8 {
        format!("{}-{}", &l[..4], &l[4..])
    } else {
        l
    }
}

fn with_query(base: &str, pairs: &[(&str, &str)]) -> String {
    match Url::parse(base) {
        Ok(mut u) => {
            {
                let mut q = u.query_pairs_mut();
                for (k, v) in pairs {
                    q.append_pair(k, v);
                }
            }
            u.to_string()
        }
        Err(_) => base.to_owned(),
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

// ---- turning a verified sign-in into a user ----

impl Server {
    /// Find or create the user for a verified sign-in, and apply the
    /// provider's group mapping. Every change is audited.
    pub(crate) async fn sign_in_identity(
        &self,
        p: &Provider,
        id: &Identity,
    ) -> Result<User, String> {
        let cfg = &p.cfg;
        let pid = cfg.id.as_str();
        let e = |e: PatinaError| e.to_string();
        let audit =
            async |actor: &str, action: &str, target: Option<&str>, detail: serde_json::Value| {
                if let Err(err) = self.db.audit(actor, action, None, target, detail).await {
                    log::error!("audit log: {err}");
                }
            };
        if !cfg.required_groups.is_empty()
            && !id.groups.iter().any(|g| cfg.required_groups.contains(g))
        {
            audit(
                &id.login,
                "login_refused",
                None,
                json!({ "provider": pid, "reason": "not in a required group" }),
            )
            .await;
            return Err("Your account is not in a group allowed to use this server.".into());
        }
        let subject = oidc::subject(cfg, id);
        if !cfg.allowed_emails.is_empty() || subject.is_none() {
            let listed = |m: &str| {
                cfg.allowed_emails.is_empty() || oidc::email_allowed(&cfg.allowed_emails, m)
            };
            let refused = match (&id.email, &subject) {
                (None, _) | (_, None) => Some((
                    "no confirmed e-mail address",
                    format!("{pid} sent no confirmed e-mail address for your account."),
                )),
                (Some(m), _) if !listed(m) => Some((
                    "e-mail address not allowed",
                    format!(
                        "{m} can't sign in here: neither the address nor its institution is on \
                         this server's list yet."
                    ),
                )),
                _ => None,
            };
            if let Some((reason, message)) = refused {
                audit(
                    &id.login,
                    "login_refused",
                    None,
                    json!({ "provider": pid, "reason": reason }),
                )
                .await;
                return Err(format!("{message} {}", cfg.allowed_emails_help)
                    .trim_end()
                    .to_owned());
            }
        }
        let subject = subject.expect("refused above without one");
        let user = match self
            .db
            .user_by_oidc(&id.issuer, &subject)
            .await
            .map_err(e)?
        {
            Some(u) if u.disabled => {
                audit(
                    &u.login,
                    "login_refused",
                    None,
                    json!({ "provider": pid, "reason": "disabled" }),
                )
                .await;
                return Err("This Patina account is disabled.".into());
            }
            Some(u) => {
                // A sign-in by e-mailed code has no name to give but the
                // address.
                let named = !id.name.is_empty() && Some(&id.name) != id.email.as_ref();
                if named && id.name != u.display_name {
                    self.db.set_display_name(u.id, &id.name).await.map_err(e)?;
                }
                u
            }
            None if !cfg.allow_signup => {
                audit(
                    &id.login,
                    "login_refused",
                    None,
                    json!({ "provider": pid, "reason": "no account" }),
                )
                .await;
                return Err(
                    "There is no Patina account for this sign-in. Ask an administrator to add you."
                        .into(),
                );
            }
            None => {
                let base = oidc::clean_login(&id.login);
                let mut login = base.clone();
                let mut n = 2;
                while self.db.login_exists(&login).await.map_err(e)? {
                    login = format!("{base}-{n}");
                    n += 1;
                }
                let u = self
                    .db
                    .create_user(&login, &id.name, None, false)
                    .await
                    .map_err(e)?;
                self.db
                    .link_oidc(u.id, &id.issuer, &subject)
                    .await
                    .map_err(e)?;
                audit(
                    pid,
                    "user_create",
                    Some(&login),
                    json!({ "provider": pid, "subject": subject }),
                )
                .await;
                u
            }
        };

        // Their own group for their own projects, on a public server.
        self.ensure_personal_group(&user)
            .await
            .map_err(|e| e.message)?;

        // Groups and roles from the mapping rules.
        let grants = oidc::granted(cfg, id);
        let mut wanted = Vec::new();
        for g in grants.groups.values() {
            let group = match self.db.group_by_name(&g.group).await {
                Ok(group) => group,
                Err(PatinaError::NotFound(_)) => match g.create {
                    Some(level) => {
                        let group = self
                            .db
                            .create_group(
                                &g.group,
                                &format!("Made by sign-in through {pid}"),
                                level,
                            )
                            .await
                            .map_err(e)?;
                        audit(
                            pid,
                            "group_create",
                            Some(&g.group),
                            json!({ "provider": pid, "level": level }),
                        )
                        .await;
                        group
                    }
                    None => {
                        log::warn!(
                            "provider {pid} maps {} to group {}, which does not exist",
                            user.login,
                            g.group
                        );
                        continue;
                    }
                },
                Err(err) => return Err(err.to_string()),
            };
            wanted.push(group.id);
            let current = self.db.membership(group.id, user.id).await.map_err(e)?;
            let change = match &current {
                None => true,
                Some((role, Some(by))) => by == pid && *role != g.role,
                // Made by hand: left alone.
                Some((_, None)) => false,
            };
            if change {
                self.db
                    .set_managed_member(group.id, user.id, g.role, pid)
                    .await
                    .map_err(e)?;
                audit(
                    pid,
                    "member_set",
                    Some(&group.name),
                    json!({ "user": user.login, "role": g.role, "provider": pid }),
                )
                .await;
            }
        }
        if cfg.sync_on_login {
            for gid in self.db.managed_groups(user.id, pid).await.map_err(e)? {
                if !wanted.contains(&gid) {
                    self.db.remove_member(gid, user.id).await.map_err(e)?;
                    let name = self.db.group(gid).await.map(|g| g.name).unwrap_or_default();
                    audit(
                        pid,
                        "member_remove",
                        Some(&name),
                        json!({ "user": user.login, "provider": pid }),
                    )
                    .await;
                }
            }
        }
        let admin_by = self.db.admin_managed_by(user.id).await.map_err(e)?;
        if grants.admin && !user.admin {
            self.db
                .set_admin(user.id, true, Some(pid))
                .await
                .map_err(e)?;
            audit(
                pid,
                "user_admin",
                Some(&user.login),
                json!({ "admin": true, "provider": pid }),
            )
            .await;
        } else if !grants.admin
            && user.admin
            && cfg.sync_on_login
            && admin_by.as_deref() == Some(pid)
        {
            self.db.set_admin(user.id, false, None).await.map_err(e)?;
            audit(
                pid,
                "user_admin",
                Some(&user.login),
                json!({ "admin": false, "provider": pid }),
            )
            .await;
        }
        self.db.user_by_id(user.id).await.map_err(e)
    }
}

// ---- authorize and callback ----

#[derive(Deserialize)]
pub(crate) struct AuthorizeQuery {
    redirect_uri: Option<String>,
    /// The browser: where to go once signed in (a path on this server).
    next: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    #[serde(default)]
    client: String,
    device: Option<String>,
}

/// `GET /api/v1/auth/oidc/{provider}/authorize`: send the browser to the
/// provider.
pub(crate) async fn authorize(
    State(st): St,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<AuthorizeQuery>,
    headers: HeaderMap,
) -> Response {
    let Some(provider) = st.sso.provider(&id) else {
        return failed(
            &st,
            StatusCode::NOT_FOUND,
            &format!("This server has no sign-in provider {id}."),
        );
    };
    let target = if let Some(r) = q.redirect_uri {
        if let Err(m) = check_loopback(&r) {
            return failed(&st, StatusCode::BAD_REQUEST, &m);
        }
        let (Some(challenge), Some(state)) = (q.code_challenge, q.state) else {
            return failed(
                &st,
                StatusCode::BAD_REQUEST,
                "The desktop app must send code_challenge and state.",
            );
        };
        if q.code_challenge_method.as_deref() != Some("S256") || challenge.len() != 43 {
            return failed(
                &st,
                StatusCode::BAD_REQUEST,
                "Only PKCE with S256 is accepted.",
            );
        }
        Target::Desktop {
            redirect_uri: r,
            state,
            challenge,
            client: q.client,
        }
    } else if let Some(code) = q.device {
        let code = normalise_user_code(&code);
        let waiting = match st.sso.device(&code).await {
            Ok(d) => d.is_some_and(|d| d.status == DeviceStatus::Waiting),
            Err(e) => return no_records(&st, &e),
        };
        if !waiting {
            return failed(
                &st,
                StatusCode::BAD_REQUEST,
                "This code has expired or was already used. Ask the tool for a new one.",
            );
        }
        Target::Device { user_code: code }
    } else {
        Target::Browser {
            client: q.client,
            next: crate::site::safe_next(q.next.as_deref()),
        }
    };
    let callback = format!("{}/api/v1/auth/oidc/callback", public_base(&st, &headers));
    let (p, cb) = (provider.clone(), callback.clone());
    let started = match blocking(move || p.start(&cb)).await {
        Ok(s) => s,
        Err(m) => return failed(&st, StatusCode::BAD_GATEWAY, &m),
    };
    let binding = match auth::new_token() {
        Ok(b) => b,
        Err(e) => return failed(&st, StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let pending = Pending {
        provider: provider.cfg.id.clone(),
        callback,
        nonce: started.nonce,
        verifier: started.verifier,
        binding: auth::token_hash(&binding),
        target,
    };
    let state = auth::token_hash(&started.state);
    let kept = st.sso.codes.put(PENDING, &state, &pending, PENDING_LASTS);
    if let Err(e) = kept.await {
        return no_records(&st, &e);
    }
    redirect(&started.url, &[bind_cookie(&st, Some(&binding))])
}

#[derive(Deserialize)]
pub(crate) struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

/// `GET /api/v1/auth/oidc/callback`: the provider sends the browser back.
pub(crate) async fn callback(
    State(st): St,
    Query(q): Query<CallbackQuery>,
    headers: HeaderMap,
) -> Response {
    let pending: Option<Pending> = match q.state.as_deref().map(auth::token_hash) {
        Some(state) => match st.sso.codes.take(PENDING, &state).await {
            Ok(p) => p,
            Err(e) => return no_records(&st, &e),
        },
        None => None,
    };
    let provider = pending.as_ref().and_then(|p| st.sso.provider(&p.provider));
    let (Some(pending), Some(provider)) = (pending, provider) else {
        return failed(
            &st,
            StatusCode::BAD_REQUEST,
            "This sign-in has expired or was already used.",
        );
    };
    let clear = bind_cookie(&st, None);
    if cookie(&headers, BIND_COOKIE).map(auth::token_hash).as_ref() != Some(&pending.binding) {
        return failed(
            &st,
            StatusCode::BAD_REQUEST,
            "This sign-in was started in another browser. Start it again here.",
        );
    }
    let pid = pending.provider.clone();
    let mut at_provider = None;
    let result = match (q.error, q.code) {
        (Some(err), _) => Err(match q.error_description {
            Some(d) => format!("{pid} said {err}: {d}"),
            None => format!("{pid} said {err}"),
        }),
        (None, None) => Err(format!("{pid} sent no code")),
        (None, Some(code)) => {
            let (to, p) = (provider.clone(), pending.clone());
            match blocking(move || to.finish(&p.callback, &code, &p.verifier, &p.nonce)).await {
                Ok(id) => {
                    at_provider = provider_session(&provider, &id);
                    st.sign_in_identity(&provider, &id).await
                }
                Err(e) => Err(e),
            }
        }
    };
    let user = match result {
        Ok(u) => u,
        Err(m) => {
            log::warn!("single sign-on through {pid} failed: {m}");
            let _ = st
                .db
                .audit(
                    &pid,
                    "login_failed",
                    None,
                    None,
                    json!({ "provider": pid, "reason": m }),
                )
                .await;
            return match &pending.target {
                Target::Desktop {
                    redirect_uri,
                    state,
                    ..
                } => redirect(
                    &with_query(
                        redirect_uri,
                        &[
                            ("error", "access_denied"),
                            ("error_description", &m),
                            ("state", state),
                        ],
                    ),
                    &[clear],
                ),
                _ => failed(&st, StatusCode::FORBIDDEN, &m),
            };
        }
    };
    match &pending.target {
        Target::Desktop {
            redirect_uri,
            state,
            challenge,
            client,
        } => {
            let code = match auth::new_token() {
                Ok(c) => c,
                Err(e) => return failed(&st, StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            };
            let issued = Issued {
                user: user.id,
                challenge: challenge.clone(),
                redirect_uri: redirect_uri.clone(),
                client: client.clone(),
                provider: pid,
            };
            let (key, lasts) = (auth::token_hash(&code), Duration::from_secs(CODE_SECS));
            if let Err(e) = st.sso.codes.put(CODES, &key, &issued, lasts).await {
                return no_records(&st, &e);
            }
            redirect(
                &with_query(redirect_uri, &[("code", &code), ("state", state)]),
                &[clear],
            )
        }
        Target::Browser { client, next } => {
            let name = format!("browser: {client}");
            let token = match st.new_session(&user, &name).await {
                Ok(t) => t,
                Err(e) => return failed(&st, StatusCode::INTERNAL_SERVER_ERROR, &e.message),
            };
            st.audit_as(
                &user,
                "login",
                json!({ "client": client, "session": "browser", "provider": pid }),
            )
            .await;
            let provider = provider_cookie(&st, at_provider.as_deref());
            redirect(next, &[clear, st.session_cookie(Some(&token)), provider])
        }
        Target::Device { user_code } => match approve_device(&st, user_code, &user, &pid).await {
            Ok(client) => {
                let mut r = page(
                    &st,
                    StatusCode::OK,
                    "Signed in",
                    &format!(
                        "<p>You are signed in as <b>{}</b>. Go back to {}; it will carry on by itself.</p><p>You can close this tab.</p>",
                        esc(&user.login),
                        esc(&client)
                    ),
                );
                if let Ok(v) = clear.parse() {
                    r.headers_mut().append(header::SET_COOKIE, v);
                }
                r
            }
            Err(m) => failed(&st, StatusCode::BAD_REQUEST, &m),
        },
    }
}

// ---- the token endpoint ----

#[derive(Deserialize)]
pub(crate) struct TokenRequest {
    grant_type: String,
    code: Option<String>,
    code_verifier: Option<String>,
    redirect_uri: Option<String>,
    device_code: Option<String>,
}

fn oauth_error(status: StatusCode, error: &str, description: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "error": error, "error_description": description })),
    )
        .into_response()
}

fn token_reply(st: &Server, user: &User, token: &str) -> Response {
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "access_token": token,
            "token_type": "Bearer",
            "expires_in": st.config().sessions.max_secs,
            "user": user,
        })),
    )
        .into_response()
}

/// `POST /api/v1/auth/token` (form-encoded, as RFC 6749 asks): a one-time
/// code and PKCE verifier from the desktop app, or a device code.
pub(crate) async fn token(State(st): St, Form(r): Form<TokenRequest>) -> Response {
    let bad = |e: &str, d: &str| oauth_error(StatusCode::BAD_REQUEST, e, d);
    let no_records = |e: PatinaError| {
        log::error!("sign-in: {e}");
        let status = StatusCode::INTERNAL_SERVER_ERROR;
        oauth_error(
            status,
            "server_error",
            "the server's database did not answer",
        )
    };
    match r.grant_type.as_str() {
        "authorization_code" => {
            let (Some(code), Some(verifier), Some(redirect_uri)) =
                (r.code, r.code_verifier, r.redirect_uri)
            else {
                return bad(
                    "invalid_request",
                    "code, code_verifier and redirect_uri are required",
                );
            };
            let issued: Issued = match st.sso.codes.take(CODES, &auth::token_hash(&code)).await {
                Ok(Some(i)) => i,
                Ok(None) => {
                    return bad("invalid_grant", "the code has expired or was already used");
                }
                Err(e) => return no_records(e),
            };
            if issued.redirect_uri != redirect_uri {
                return bad("invalid_grant", "redirect_uri does not match");
            }
            if !(43..=128).contains(&verifier.len()) || s256(&verifier) != issued.challenge {
                return bad("invalid_grant", "the PKCE verifier does not match");
            }
            let user = match st.db.user_by_id(issued.user).await {
                Ok(u) if !u.disabled => u,
                _ => return bad("invalid_grant", "this account is disabled"),
            };
            let token = match st
                .new_session(&user, &format!("desktop: {}", issued.client))
                .await
            {
                Ok(t) => t,
                Err(e) => return oauth_error(e.status, "server_error", &e.message),
            };
            st.audit_as(
                &user,
                "login",
                json!({ "client": issued.client, "provider": issued.provider }),
            )
            .await;
            token_reply(&st, &user, &token)
        }
        DEVICE_GRANT => {
            let Some(dc) = r.device_code else {
                return bad("invalid_request", "device_code is required");
            };
            let key = auth::token_hash(&dc);
            // What the poll finds; a request that was settled is gone after it.
            let poll = |dev: &mut Option<Device>| {
                let d = dev.as_mut()?;
                let now = now_ms();
                let too_soon = d.last_poll.is_some_and(|t| {
                    let passed = u64::try_from(now.saturating_sub(t)).unwrap_or(0);
                    passed < d.interval * 1000
                });
                d.last_poll = Some(now);
                if too_soon {
                    d.interval += 5;
                    return Some(None);
                }
                let found = (d.status, d.client.clone());
                if d.status != DeviceStatus::Waiting {
                    *dev = None;
                }
                Some(Some(found))
            };
            let (status, client) = match st.sso.codes.change(DEVICES, &key, None, poll).await {
                Ok(Some(Some(found))) => found,
                Ok(Some(None)) => return bad("slow_down", "polling too often"),
                Ok(None) => return bad("expired_token", "the device code has expired"),
                Err(e) => return no_records(e),
            };
            match status {
                DeviceStatus::Waiting => bad(
                    "authorization_pending",
                    "waiting for the person to approve the sign-in",
                ),
                DeviceStatus::Denied => bad("access_denied", "the person refused the sign-in"),
                DeviceStatus::Approved(uid) => {
                    let user = match st.db.user_by_id(uid).await {
                        Ok(u) if !u.disabled => u,
                        _ => return bad("access_denied", "this account is disabled"),
                    };
                    let token = match st.new_session(&user, &format!("device: {client}")).await {
                        Ok(t) => t,
                        Err(e) => return oauth_error(e.status, "server_error", &e.message),
                    };
                    token_reply(&st, &user, &token)
                }
            }
        }
        g => bad(
            "unsupported_grant_type",
            &format!("{g} is not supported here"),
        ),
    }
}

// ---- device sign-in ----

#[derive(Deserialize)]
pub(crate) struct DeviceRequest {
    #[serde(default)]
    client: String,
}

/// `POST /api/v1/auth/device`: a tool with no browser asks to sign in.
pub(crate) async fn device_start(
    State(st): St,
    Peer(peer): Peer,
    headers: HeaderMap,
    Form(r): Form<DeviceRequest>,
) -> Response {
    let codes = (auth::new_token(), new_user_code());
    let (Ok(device_code), Ok(user_code)) = codes else {
        return oauth_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "no randomness",
        );
    };
    let key = auth::token_hash(&device_code);
    let client = if r.client.trim().is_empty() {
        "a Patina tool".to_owned()
    } else {
        r.client.trim().chars().take(120).collect()
    };
    let device = Device {
        client,
        ip: peer.map(|p| p.ip().to_string()),
        asked_at: crate::db::now(),
        status: DeviceStatus::Waiting,
        last_poll: None,
        interval: POLL_SECS,
    };
    let kept = async {
        let codes = &st.sso.codes;
        codes.put(DEVICES, &key, &device, PENDING_LASTS).await?;
        codes.put(USER_CODES, &user_code, &key, PENDING_LASTS).await
    };
    if let Err(e) = kept.await {
        log::error!("sign-in: {e}");
        return oauth_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "the server's database did not answer",
        );
    }
    let base = public_base(&st, &headers);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "device_code": device_code,
            "user_code": user_code,
            "verification_uri": format!("{base}/device"),
            "verification_uri_complete": format!("{base}/device?code={user_code}"),
            "expires_in": PENDING_SECS,
            "interval": POLL_SECS,
        })),
    )
        .into_response()
}

async fn approve_device(
    st: &Server,
    user_code: &str,
    user: &User,
    how: &str,
) -> Result<String, String> {
    let Device { client, ip, .. } = st
        .sso
        .settle(user_code, DeviceStatus::Approved(user.id))
        .await
        .map_err(|e| {
            log::error!("sign-in: {e}");
            "The server could not keep this sign-in. Ask the tool for a new code."
        })?
        .ok_or("This code has expired or was already used. Ask the tool for a new one.")?;
    st.audit_as(
        user,
        "device_approve",
        json!({ "client": client, "ip": ip, "provider": how }),
    )
    .await;
    Ok(client)
}

#[derive(Deserialize)]
pub(crate) struct DevicePageQuery {
    code: Option<String>,
}

fn code_form(note: &str) -> String {
    format!(
        r#"{note}<form method="get" action="/device">
<label for="code">Code shown by the tool</label>
<input id="code" name="code" autocomplete="off" autocapitalize="characters" placeholder="BCDF-GHJK" autofocus>
<button class="primary" type="submit">Continue</button></form>"#
    )
}

/// `GET /device`: type the code, check the request, and sign in.
pub(crate) async fn device_page(State(st): St, Query(q): Query<DevicePageQuery>) -> Response {
    let Some(code) = q
        .code
        .map(|c| normalise_user_code(&c))
        .filter(|c| !c.is_empty())
    else {
        return page(
            &st,
            StatusCode::OK,
            "Sign in a Patina tool",
            &code_form("<p>Type the code the tool showed you.</p>"),
        );
    };
    let dev = match st.sso.device(&code).await {
        Ok(d) => d,
        Err(e) => return no_records(&st, &e),
    };
    let Some(d) = dev else {
        return page(
            &st,
            StatusCode::NOT_FOUND,
            "Sign in a Patina tool",
            &code_form(
                "<p class=\"error\">That code is not valid, or it has expired. Check it, or ask the tool for a new one.</p>",
            ),
        );
    };
    let mut body = format!(
        r#"<p>Someone asked to sign in to this server as you:</p>
<p class="who"><b>{client}</b><br>from {ip}<br>at {at}</p>
<p class="warn">Continue only if you started this yourself, just now. Never approve a code someone sent you.</p>"#,
        client = esc(&d.client),
        ip = esc(d.ip.as_deref().unwrap_or("an unknown address")),
        at = esc(&d.asked_at),
    );
    let code_q: String = code.clone();
    for p in &st.sso.providers {
        let info = p.info();
        body.push_str(&format!(
            r#"<a class="button primary" href="/api/v1/auth/oidc/{id}/authorize?device={code}">{label}</a>"#,
            id = esc(&info.id),
            code = esc(&code_q),
            label = esc(&info.label)
        ));
    }
    if st.passwords_allowed() {
        if !st.sso.providers.is_empty() {
            body.push_str(r#"<p class="or">or with a password</p>"#);
        }
        body.push_str(&format!(
            r#"<form method="post" action="/device">
<input type="hidden" name="user_code" value="{code}"><input type="hidden" name="action" value="approve">
<label for="login">Login</label><input id="login" name="login" autocomplete="username">
<label for="password">Password</label><input id="password" name="password" type="password" autocomplete="current-password">
<button type="submit"{primary}>Sign in</button></form>"#,
            code = esc(&code),
            primary = if st.sso.providers.is_empty() {
                " class=\"primary\""
            } else {
                ""
            }
        ));
    }
    body.push_str(&format!(
        r#"<form method="post" action="/device"><input type="hidden" name="user_code" value="{}"><input type="hidden" name="action" value="deny">
<button type="submit">This was not me</button></form>"#,
        esc(&code)
    ));
    page(&st, StatusCode::OK, "Sign in a Patina tool", &body)
}

#[derive(Deserialize)]
pub(crate) struct DeviceForm {
    user_code: String,
    action: String,
    #[serde(default)]
    login: String,
    #[serde(default)]
    password: String,
}

/// `POST /device`: approve with a password, or refuse.
pub(crate) async fn device_post(
    State(st): St,
    Peer(peer): Peer,
    Form(f): Form<DeviceForm>,
) -> Response {
    let code = normalise_user_code(&f.user_code);
    if f.action == "deny" {
        match st.sso.settle(&code, DeviceStatus::Denied).await {
            Ok(Some(d)) => {
                let detail = json!({ "client": d.client, "ip": d.ip });
                let _ = st.db.audit("-", "device_deny", None, None, detail).await;
            }
            Ok(None) => {}
            Err(e) => return no_records(&st, &e),
        }
        return page(
            &st,
            StatusCode::OK,
            "Refused",
            "<p>The tool will not be signed in. If you did not start this, tell your server administrator.</p>",
        );
    }
    let user = match st
        .check_password(&f.login, f.password, peer.map(|p| p.ip()))
        .await
    {
        Ok(u) => u,
        Err(e) => {
            return page(
                &st,
                e.status,
                "Sign in a Patina tool",
                &format!(
                    "<p class=\"error\">{}</p><p><a class=\"button\" href=\"/device?code={}\">Try again</a></p>",
                    esc(&e.message),
                    esc(&code)
                ),
            );
        }
    };
    match approve_device(&st, &code, &user, "password").await {
        Ok(client) => page(
            &st,
            StatusCode::OK,
            "Signed in",
            &format!(
                "<p>You are signed in as <b>{}</b>. Go back to {}; it will carry on by itself.</p>",
                esc(&user.login),
                esc(&client)
            ),
        ),
        Err(m) => failed(&st, StatusCode::BAD_REQUEST, &m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_redirects_only() {
        assert!(check_loopback("http://127.0.0.1:53111/cb").is_ok());
        assert!(check_loopback("http://[::1]:53111/").is_ok());
        assert!(
            check_loopback("http://127.0.0.1/cb").is_err(),
            "needs a port"
        );
        assert!(check_loopback("http://localhost:5000/cb").is_err());
        assert!(check_loopback("https://127.0.0.1:5000/cb").is_err());
        assert!(check_loopback("http://evil.example:5000/cb").is_err());
        assert!(check_loopback("http://127.0.0.1:5000/cb#x").is_err());
    }

    #[test]
    fn user_codes() {
        let c = new_user_code().unwrap();
        assert_eq!(c.len(), 9);
        assert_eq!(&c[4..5], "-");
        assert!(
            c.bytes()
                .filter(|b| *b != b'-')
                .all(|b| USER_CODE_LETTERS.contains(&b))
        );
        assert_ne!(c, new_user_code().unwrap());
        assert_eq!(normalise_user_code("bcdf ghjk"), "BCDF-GHJK");
        assert_eq!(normalise_user_code(&c.to_lowercase()), c);
    }

    #[test]
    fn pkce_s256_matches_rfc_7636() {
        // RFC 7636 appendix B.
        assert_eq!(
            s256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn pages_escape() {
        assert_eq!(
            esc("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
    }
}
