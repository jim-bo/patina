//! [`ServerStore`]: projects on a Patina server, behind [`ProjectStore`].
//!
//! The desktop app treats a server project like a local one: the same
//! trait, the same browser, the same tools. What differs is that the server
//! checks every call against the signed-in user's group permission level;
//! [`ProjectStore::access`] reports what is allowed, so the app can grey out
//! the rest with the reason, and a refused call comes back as
//! [`PatinaError::Forbidden`] with the same reason.
//!
//! Slides come back with `uri` set to their URL on the server;
//! [`ServerStore::open_slide`] opens one with the user's token.

use std::sync::Arc;

use async_trait::async_trait;
use patina_core::clinical::{Patient, Place, Table};
use patina_core::project::{
    AnnotationSet, Dataset, DatasetId, DetectionPart, DisplaySettings, NewSlide, ProjectId,
    ProjectInfo, ProjectStore, Restored, Slide, SlideId, SlideQuery, SlideRef, SlideUpdate, Tag,
    TrashEntry,
};
use patina_core::scans::ScanSet;
use patina_core::{
    Access, CachedSource, GroupRole, JobStatus, PatinaError, PermissionLevel, Result, RevisionInfo,
    TileSource,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{CACHE_BYTES, HttpSource};

/// How to reach a server.
#[derive(Debug, Clone, Default)]
pub struct ConnectOptions {
    /// Trust only this CA certificate (PEM), as for a server with a
    /// self-signed certificate. By default the operating system's trust
    /// store decides, so a hospital's own CA works once IT has installed it.
    pub ca_pem: Option<Vec<u8>>,
}

/// What a server says about itself, before sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
    pub sign_in: Vec<String>,
    pub single_user: bool,
    /// Single sign-on providers (empty on older servers).
    #[serde(default)]
    pub providers: Vec<Provider>,
    /// The PHI rules the server checks slides under (`None` on older
    /// servers), by which its slides' checks are judged out of date.
    #[serde(default)]
    pub phi_rules: Option<patina_core::phi_rules::Current>,
    /// `catalog` on a server that takes slides from public datasets only;
    /// `files` otherwise (and on older servers).
    #[serde(default)]
    pub slide_sources: String,
    /// The server refuses every change: hide editing and analysis.
    #[serde(default)]
    pub read_only: bool,
    /// The server is set up for patient data.
    #[serde(default)]
    pub phi_mode: bool,
    /// What AI agents may see there: `any`, `approved` or `off` (empty on
    /// older servers).
    #[serde(default)]
    pub agents: String,
    /// Nobody signs in (a published view-only site): connect with
    /// [`ServerStore::anonymous`].
    #[serde(default)]
    pub anonymous: bool,
    /// The site also shows published projects, whoever is signed in.
    #[serde(default)]
    pub public_site: bool,
    /// The largest request the server takes, in bytes (0 on older servers,
    /// which don't say).
    #[serde(default)]
    pub max_request_bytes: u64,
    /// The server takes slides that each person opens with their own
    /// Hugging Face account.
    #[serde(default)]
    pub own_accounts: bool,
}

/// A single sign-on provider a server offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub login: String,
    pub display_name: String,
    pub admin: bool,
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub level: PermissionLevel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Membership {
    pub group: Group,
    pub role: GroupRole,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Me {
    pub user: User,
    pub groups: Vec<Membership>,
    /// The server's terms of use, if it has any, and whether this person
    /// accepted them. Until they do, other calls are refused.
    #[serde(default)]
    pub terms: Option<TermsState>,
}

impl Me {
    /// Whoever looks at a view-only site: no account, no groups.
    pub fn visitor() -> Self {
        Self {
            user: User {
                id: 0,
                login: String::new(),
                display_name: "Visitor".into(),
                admin: false,
                disabled: false,
            },
            groups: Vec::new(),
            terms: None,
        }
    }

    /// The server's terms of use, when they have yet to be accepted.
    pub fn terms_pending(&self) -> Option<&TermsState> {
        self.terms.as_ref().filter(|t| t.accepted_at.is_none())
    }
}

/// Which terms of use a server has, and when they were accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermsState {
    pub version: String,
    pub title: String,
    #[serde(default)]
    pub accepted_at: Option<String>,
}

/// A server's terms of use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terms {
    pub version: String,
    pub title: String,
    /// The text, as Markdown.
    pub markdown: String,
    pub html: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub login: String,
    pub display_name: String,
    pub role: GroupRole,
}

/// A person, as others see them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub login: String,
    #[serde(default)]
    pub display_name: String,
}

impl Person {
    /// What to call them: their display name, or the login without one.
    pub fn name(&self) -> &str {
        Some(self.display_name.trim())
            .filter(|n| !n.is_empty())
            .unwrap_or(&self.login)
    }
}

/// Someone a project is shared with, or a group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    #[serde(default)]
    pub user: Option<Person>,
    #[serde(default)]
    pub group: Option<String>,
    pub level: PermissionLevel,
    /// It has no effect now, by the server's settings.
    #[serde(default)]
    pub paused: bool,
}

/// Someone who asked for access.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessRequest {
    pub user: Person,
}

/// Who projects can be shared with on a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sharing {
    /// Anyone with an account, and any group.
    Anyone,
    /// The members of the project's own group.
    Group,
    Off,
}

/// Who can open a project, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSharing {
    pub owner: Person,
    pub group: Group,
    /// How many people are in the group.
    pub group_size: usize,
    /// Who is in the group, for its members; empty for others.
    pub members: Vec<Member>,
    pub shares: Vec<Share>,
    /// Who asked for access, for those who may give it.
    pub requests: Vec<AccessRequest>,
    /// The caller may change this.
    pub may_share: bool,
    /// Why not.
    #[serde(default)]
    pub why_not: Option<String>,
    pub sharing: Sharing,
}

/// A person or a group, to share with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    Person(Person),
    /// By its name.
    Group(String),
}

impl Who {
    fn json(&self) -> Value {
        match self {
            Self::Person(p) => serde_json::json!({ "user": p.login }),
            Self::Group(g) => serde_json::json!({ "group": g }),
        }
    }
}

impl Share {
    pub fn who(&self) -> Option<Who> {
        match (&self.user, &self.group) {
            (Some(p), _) => Some(Who::Person(p.clone())),
            (None, Some(g)) => Some(Who::Group(g.clone())),
            (None, None) => None,
        }
    }
}

/// People and groups that a search found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub people: Vec<Person>,
    pub groups: Vec<String>,
}

impl ProjectSharing {
    /// Everyone who has a name of their own on the project: its owner, who
    /// it is shared with, then its group where that opens it.
    pub fn people(&self) -> Vec<Person> {
        let open = self.group.level != PermissionLevel::Private
            || self
                .shares
                .iter()
                .any(|s| s.group.as_ref() == Some(&self.group.name));
        let shared = self.shares.iter().filter(|s| !s.paused);
        let members = self
            .members
            .iter()
            .filter(|m| open || m.role == GroupRole::Owner)
            .map(|m| Person {
                login: m.login.clone(),
                display_name: m.display_name.clone(),
            });
        let mut out: Vec<Person> = Vec::new();
        for p in std::iter::once(self.owner.clone())
            .chain(shared.filter_map(|s| s.user.clone()))
            .chain(members)
        {
            if !out.iter().any(|o| o.login == p.login) {
                out.push(p);
            }
        }
        out
    }
}

/// Someone who finished a slide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finished {
    pub user: Person,
    pub at: String,
}

/// Whether a project is read independently, and who finished what.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub on: bool,
    /// The caller reads here, so others' work is hidden from them.
    pub reads: bool,
    /// The caller may turn it on and off.
    pub may_change: bool,
    /// By slide id: who has finished it, the first one first.
    pub finished: std::collections::BTreeMap<String, Vec<Finished>>,
}

/// A project as a server lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerProject {
    #[serde(flatten)]
    pub info: ProjectInfo,
    pub group: Group,
    pub owner: String,
    pub access: Access,
    /// When the server will delete this project unless someone uses it
    /// (personal projects on a public server).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
}

/// A file or folder in the server's slide folders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: i64,
    pub at: String,
    pub actor: String,
    pub action: String,
    pub project: Option<String>,
    pub target: Option<String>,
    pub detail: Value,
}

/// Percent-encode one path segment (or query value).
pub(crate) fn seg(s: &str) -> String {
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

use crate::http::Agent;
use crate::http_err;

/// A GET returning the content type and body.
pub(crate) fn call_get(
    agent: &Agent,
    url: &str,
    token: Option<&str>,
) -> Result<(Option<String>, Vec<u8>)> {
    let r = agent.call("GET", url, token, None, "")?;
    Ok((r.content_type, r.body))
}

/// One HTTP call returning the status and body. `body` is JSON or raw.
fn call(
    agent: &Agent,
    method: &str,
    url: &str,
    token: Option<&str>,
    body: Option<Vec<u8>>,
    content_type: &str,
) -> Result<(u16, Vec<u8>)> {
    let r = agent.call(method, url, token, body.as_deref(), content_type)?;
    Ok((r.status, r.body))
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|e| http_err(format!("unexpected reply: {e}")))
}

/// The server's description, without signing in.
pub fn server_info(url: &str, opts: &ConnectOptions) -> Result<ServerInfo> {
    let a = Agent::new(opts)?;
    let url = format!("{}/api/v1/server", url.trim_end_matches('/'));
    parse(&call(&a, "GET", &url, None, None, "")?.1)
}

/// A signed-in connection to a Patina server.
pub struct ServerStore {
    base: String,
    name: String,
    token: String,
    me: Me,
    agent: Agent,
    /// The PHI rules the server said it checks under.
    phi_rules: Option<patina_core::phi_rules::Current>,
    /// The server takes no changes ([`ServerInfo::read_only`]).
    read_only: bool,
    /// [`ServerInfo::agents`], as it was when signing in.
    agents: String,
    /// Nobody is signed in ([`ServerInfo::anonymous`]).
    anonymous: bool,
    /// [`ServerInfo::max_request_bytes`].
    max_request_bytes: u64,
    /// [`ServerInfo::own_accounts`].
    own_accounts: bool,
    /// [`ServerInfo::single_user`]: one account on this computer.
    single_user: bool,
    /// Published projects sit beside the person's own
    /// ([`ServerInfo::public_site`]).
    public_site: bool,
}

#[derive(Deserialize)]
struct LoginReply {
    token: String,
}

#[derive(Deserialize)]
struct Count {
    count: usize,
}

#[derive(Deserialize)]
struct Created {
    id: String,
}

#[derive(Deserialize)]
struct Saved {
    revision: u64,
}

impl ServerStore {
    /// Sign in with a login and password.
    pub fn login(url: &str, login: &str, password: &str, opts: &ConnectOptions) -> Result<Self> {
        let agent = Agent::new(opts)?;
        let base = url.trim_end_matches('/').to_owned();
        let body = json!({ "login": login, "password": password, "client": client_name() });
        let (_, bytes) = call(
            &agent,
            "POST",
            &format!("{base}/api/v1/auth/login"),
            None,
            Some(body.to_string().into_bytes()),
            "application/json",
        )?;
        let r: LoginReply = parse(&bytes)?;
        Self::connect(base, r.token, agent)
    }

    /// Try a server as a guest: `POST /auth/guest` makes a new account with
    /// no password (on a server with `[guests]`), and this signs in as it.
    pub fn guest(url: &str, opts: &ConnectOptions) -> Result<Self> {
        let agent = Agent::new(opts)?;
        let base = url.trim_end_matches('/').to_owned();
        let body = json!({ "client": client_name() });
        let (_, bytes) = call(
            &agent,
            "POST",
            &format!("{base}/api/v1/auth/guest"),
            None,
            Some(body.to_string().into_bytes()),
            "application/json",
        )?;
        let r: LoginReply = parse(&bytes)?;
        Self::connect(base, r.token, agent)
    }

    /// Open a view-only site, where nobody signs in
    /// ([`ServerInfo::anonymous`]). Fails on a server that wants a sign-in.
    pub fn anonymous(url: &str, opts: &ConnectOptions) -> Result<Self> {
        let s = Self::connect(
            url.trim_end_matches('/').to_owned(),
            String::new(),
            Agent::new(opts)?,
        )?;
        if !s.anonymous {
            return Err(PatinaError::Unauthorized(
                "this server needs a sign-in".into(),
            ));
        }
        Ok(s)
    }

    /// Use a token from an earlier sign-in.
    pub fn with_token(url: &str, token: &str, opts: &ConnectOptions) -> Result<Self> {
        Self::connect(
            url.trim_end_matches('/').to_owned(),
            token.to_owned(),
            Agent::new(opts)?,
        )
    }

    /// Sign in to the server `patina serve` runs on this computer, with the
    /// token it wrote to `local-token` in `data_dir`.
    pub fn local(url: &str, data_dir: &std::path::Path) -> Result<Self> {
        let token = std::fs::read_to_string(data_dir.join("local-token"))?;
        Self::with_token(url, token.trim(), &ConnectOptions::default())
    }

    /// The browser build: use the session cookie the page already has, if
    /// any. No token is held; the browser sends the cookie.
    #[cfg(target_arch = "wasm32")]
    pub fn browser_session(url: &str) -> Result<Self> {
        Self::connect(
            url.trim_end_matches('/').to_owned(),
            String::new(),
            Agent::new(&ConnectOptions::default())?,
        )
    }

    /// The browser build: sign in with a login and password. The server
    /// answers with an HttpOnly session cookie, which page scripts (and
    /// this code) cannot read.
    #[cfg(target_arch = "wasm32")]
    pub fn browser_login(url: &str, login: &str, password: &str) -> Result<Self> {
        let body = json!({ "login": login, "password": password, "client": client_name() });
        Self::browser_sign_in(url, body)
    }

    /// The browser build: sign in with a one-time code from a sign-in link
    /// (`patina serve` prints one).
    #[cfg(target_arch = "wasm32")]
    pub fn browser_code(url: &str, code: &str) -> Result<Self> {
        Self::browser_sign_in(url, json!({ "code": code, "client": client_name() }))
    }

    #[cfg(target_arch = "wasm32")]
    fn browser_sign_in(url: &str, body: Value) -> Result<Self> {
        let agent = Agent::new(&ConnectOptions::default())?;
        let base = url.trim_end_matches('/').to_owned();
        call(
            &agent,
            "POST",
            &format!("{base}/api/v1/auth/session"),
            None,
            Some(body.to_string().into_bytes()),
            "application/json",
        )?;
        Self::connect(base, String::new(), agent)
    }

    fn connect(base: String, token: String, agent: Agent) -> Result<Self> {
        let info: ServerInfo = parse(
            &call(
                &agent,
                "GET",
                &format!("{base}/api/v1/server"),
                None,
                None,
                "",
            )?
            .1,
        )?;
        // A view-only site has no accounts: everyone is a visitor.
        let me: Me = if info.anonymous {
            Me::visitor()
        } else {
            parse(
                &call(
                    &agent,
                    "GET",
                    &format!("{base}/api/v1/me"),
                    Some(&token),
                    None,
                    "",
                )?
                .1,
            )?
        };
        Ok(Self {
            base,
            name: info.name,
            token: if info.anonymous { String::new() } else { token },
            me,
            agent,
            phi_rules: info.phi_rules,
            read_only: info.read_only || info.anonymous,
            agents: info.agents,
            anonymous: info.anonymous,
            public_site: info.public_site,
            max_request_bytes: info.max_request_bytes,
            own_accounts: info.own_accounts,
            single_user: info.single_user,
        })
    }

    /// The server takes no changes: editing and analysis are hidden.
    pub fn read_only(&self) -> bool {
        self.read_only
    }

    /// What AI agents may see there ([`ServerInfo::agents`]): `any`,
    /// `approved` or `off`, as it was when signing in.
    pub fn agents(&self) -> &str {
        &self.agents
    }

    /// The server takes slides that each person opens with their own
    /// Hugging Face account, connected on its web page.
    pub fn own_accounts(&self) -> bool {
        self.own_accounts
    }

    /// The server has one account on this computer (`patina serve`).
    pub fn single_user(&self) -> bool {
        self.single_user
    }

    /// A view-only site: nobody is signed in.
    pub fn is_anonymous(&self) -> bool {
        self.anonymous
    }

    pub fn url(&self) -> &str {
        &self.base
    }

    /// The sign-in token, for keeping in the system keychain.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// The signed-in user and their groups, as of sign-in.
    pub fn me(&self) -> &Me {
        &self.me
    }

    pub fn login_name(&self) -> &str {
        &self.me.user.login
    }

    fn req<T: DeserializeOwned>(&self, method: &str, path: &str, body: Option<Value>) -> Result<T> {
        let bytes = self.raw(method, path, body)?;
        parse(&bytes)
    }

    pub(crate) fn raw(&self, method: &str, path: &str, body: Option<Value>) -> Result<Vec<u8>> {
        let url = format!("{}/api/v1{path}", self.base);
        Ok(call(
            &self.agent,
            method,
            &url,
            Some(&self.token),
            body.map(|b| b.to_string().into_bytes()),
            "application/json",
        )?
        .1)
    }

    fn unit(&self, method: &str, path: &str, body: Option<Value>) -> Result<()> {
        self.raw(method, path, body).map(|_| ())
    }

    // The same three, for the store's async methods: in the browser they
    // don't hold up the page (see `Agent::call_async`).

    async fn req_a<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<T> {
        let bytes = self.raw_a(method, path, body).await?;
        parse(&bytes)
    }

    pub(crate) async fn raw_a(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Vec<u8>> {
        let url = format!("{}/api/v1{path}", self.base);
        Ok(self
            .agent
            .call_async(
                method,
                &url,
                Some(&self.token),
                body.map(|b| b.to_string().into_bytes()),
                "application/json",
            )
            .await?
            .body)
    }

    async fn unit_a(&self, method: &str, path: &str, body: Option<Value>) -> Result<()> {
        self.raw_a(method, path, body).await.map(|_| ())
    }

    fn absolute(&self, uri: &mut String) {
        if uri.starts_with('/') {
            *uri = format!("{}{uri}", self.base);
        }
    }

    /// Open a slide of this server (its `uri` from [`ProjectStore`] calls)
    /// with the user's token, behind an encoded-tile cache.
    pub fn open_slide(&self, uri: &str) -> Result<Arc<dyn TileSource>> {
        let src = HttpSource::connect_with(uri, self.agent.clone(), Some(self.token.clone()))?;
        Ok(Arc::new(CachedSource::new(src, CACHE_BYTES)))
    }

    /// Revoke the token, or in the browser end the cookie session.
    pub fn logout(&self) -> Result<()> {
        if self.token.is_empty() {
            self.unit("DELETE", "/auth/session", None)
        } else {
            self.unit("POST", "/auth/logout", None)
        }
    }

    /// Who is signed in, as of now (not as of sign-in).
    pub fn fetch_me(&self) -> Result<Me> {
        self.req("GET", "/me", None)
    }

    /// The server's terms of use.
    pub fn terms(&self) -> Result<Terms> {
        self.req("GET", "/terms", None)
    }

    /// Accept `version` of the terms of use (the one shown to the person).
    pub fn accept_terms(&self, version: &str) -> Result<()> {
        self.unit("POST", "/terms/accept", Some(json!({ "version": version })))
    }

    /// Projects with their group, owner and the user's access.
    pub fn server_projects(&self) -> Result<Vec<ServerProject>> {
        self.req("GET", "/projects", None)
    }

    /// `POST /projects/{p}/slides/register`: add up to 200 server files or
    /// streamed URLs at once, with cases, key-values and a dataset. `body`
    /// is the request as `docs/server.md` describes it.
    pub fn register_slides(&self, project: &str, body: Value) -> Result<Value> {
        self.req(
            "POST",
            &format!("{}/slides/register", Self::p(project)),
            Some(body),
        )
    }

    /// `GET /projects/{p}/phi`: each slide's PHI state.
    pub fn phi_states(&self, project: &str) -> Result<Value> {
        self.req("GET", &format!("{}/phi", Self::p(project)), None)
    }

    /// `GET /projects/{p}/shares`: who can open a project, and why.
    pub fn sharing(&self, project: &str) -> Result<ProjectSharing> {
        self.req("GET", &format!("{}/shares", Self::p(project)), None)
    }

    /// `PUT /projects/{p}/shares`: share a project, or change what someone
    /// may do; also answers a request for access.
    pub fn share(
        &self,
        project: &str,
        who: &Who,
        level: PermissionLevel,
    ) -> Result<ProjectSharing> {
        let mut body = who.json();
        body["level"] = serde_json::json!(level);
        self.req("PUT", &format!("{}/shares", Self::p(project)), Some(body))
    }

    /// `POST /projects/{p}/shares/remove`: stop sharing with someone, turn
    /// down a request, or leave the project.
    pub fn unshare(&self, project: &str, who: &Who) -> Result<()> {
        let url = format!("{}/shares/remove", Self::p(project));
        self.unit("POST", &url, Some(who.json()))
    }

    /// `GET /people`: people and groups to share a project with, by part of
    /// a name.
    pub fn find_people(&self, project: &str, words: &str) -> Result<Found> {
        let url = format!("/people?q={}&project={}", seg(words), seg(project));
        self.req("GET", &url, None)
    }

    /// `GET /projects/{p}/reading`: whether the project is read
    /// independently, and who finished which slide.
    pub fn reading(&self, project: &str) -> Result<Reading> {
        self.req("GET", &format!("{}/reading", Self::p(project)), None)
    }

    /// `PUT /projects/{p}/reading`: read the project independently, or stop.
    pub fn read_independently(&self, project: &str, on: bool) -> Result<Reading> {
        let url = format!("{}/reading", Self::p(project));
        self.req("PUT", &url, Some(serde_json::json!({ "on": on })))
    }

    /// `POST .../slides/{s}/finish`: the caller has finished reading the
    /// slide. It can't be taken back.
    pub fn finish_reading(&self, project: &str, slide: &str) -> Result<Reading> {
        let url = format!("{}/finish", Self::s(project, slide));
        self.req("POST", &url, Some(serde_json::json!({})))
    }

    /// The caller's home page data (`GET /api/v1/home`).
    pub fn home(&self) -> Result<patina_core::home::HomeSummary> {
        self.req("GET", "/home", None)
    }

    /// `GET /my-work`: the signed-in user's review cases across projects.
    pub fn my_work(&self) -> Result<patina_core::work::MyWork> {
        self.req("GET", "/my-work", None)
    }

    /// `GET .../slides/{s}/views`: where agents have looked, as cells
    /// (`grid` along the long edge) with the finest zoom of each.
    pub fn slide_views(&self, project: &str, slide: &str, grid: usize) -> Result<Value> {
        let base = Self::s(project, slide);
        self.req("GET", &format!("{base}/views?grid={grid}"), None)
    }

    /// `GET /projects/{p}/workflows` without the progress counts, which
    /// take the server reading every slide.
    pub fn workflows_brief(&self, project: &str) -> Result<Value> {
        let base = format!("{}/workflows?brief=true", Self::p(project));
        self.req("GET", &base, None)
    }

    /// `GET /projects/{p}/workflows`, or one workflow in full.
    pub fn workflows(&self, project: &str, workflow: Option<&str>) -> Result<Value> {
        let base = format!("{}/workflows", Self::p(project));
        match workflow {
            Some(w) => self.req("GET", &format!("{base}/{}", seg(w)), None),
            None => self.req("GET", &base, None),
        }
    }

    /// `POST /projects/{p}/workflows`: set up a review workflow. `body` is
    /// the request as `docs/workflows.md` describes it.
    pub fn create_workflow(&self, project: &str, body: Value) -> Result<Value> {
        self.req(
            "POST",
            &format!("{}/workflows", Self::p(project)),
            Some(body),
        )
    }

    /// Give `cases` to `assignee`, or take them back with `None`.
    pub fn assign_cases(
        &self,
        project: &str,
        workflow: &str,
        cases: &[String],
        assignee: Option<&str>,
    ) -> Result<Value> {
        self.req(
            "POST",
            &format!("{}/workflows/{}/assign", Self::p(project), seg(workflow)),
            Some(json!({ "cases": cases, "assignee": assignee })),
        )
    }

    /// Hand the workflow's unassigned cases to its reviewers.
    pub fn distribute_cases(&self, project: &str, workflow: &str) -> Result<Value> {
        self.req(
            "POST",
            &format!(
                "{}/workflows/{}/distribute",
                Self::p(project),
                seg(workflow)
            ),
            Some(json!({})),
        )
    }

    /// Run a workflow's automatic steps where they are ready (`body`:
    /// optional `step` and `slides`); returns the jobs started.
    pub fn run_workflow(&self, project: &str, workflow: &str, body: Value) -> Result<Value> {
        self.req(
            "POST",
            &format!("{}/workflows/{}/run", Self::p(project), seg(workflow)),
            Some(body),
        )
    }

    /// Answers to a workflow step's sheet on one slide; `agent` when an
    /// agent or script asked rather than a person.
    pub fn answer_step(
        &self,
        project: &str,
        workflow: &str,
        slide: &str,
        step: &str,
        answers: Value,
        agent: bool,
    ) -> Result<Value> {
        self.req(
            "POST",
            &format!("{}/workflows/{}/answer", Self::p(project), seg(workflow)),
            Some(json!({ "slide": slide, "step": step, "answers": answers, "agent": agent })),
        )
    }

    /// Create a project in `group`, or the user's only group.
    pub fn create_project(
        &self,
        name: &str,
        description: &str,
        group: Option<&str>,
    ) -> Result<ServerProject> {
        self.req(
            "POST",
            "/projects",
            Some(json!({ "name": name, "description": description, "group": group })),
        )
    }

    /// Move a project to another group.
    pub fn move_project(&self, project: &str, group: &str) -> Result<ServerProject> {
        self.req(
            "PATCH",
            &format!("/projects/{}", seg(project)),
            Some(json!({ "group": group })),
        )
    }

    /// Delete a project (the server keeps the file in its trash folder).
    pub fn delete_project(&self, project: &str) -> Result<()> {
        self.unit("DELETE", &format!("/projects/{}", seg(project)), None)
    }

    /// Browse the server's slide folders; `None` lists the folders.
    pub fn list_files(&self, dir: Option<&str>) -> Result<Vec<FileEntry>> {
        match dir {
            None => self.req("GET", "/files", None),
            Some(d) => self.req("GET", &format!("/files?dir={}", seg(d)), None),
        }
    }

    /// The audit log, newest first: one project's, or (admins) all.
    pub fn audit_log(&self, project: Option<&str>, limit: usize) -> Result<Vec<AuditEntry>> {
        let mut q = format!("/audit?limit={limit}");
        if let Some(p) = project {
            q.push_str(&format!("&project={}", seg(p)));
        }
        self.req("GET", &q, None)
    }

    // ---- analysis on the server ----

    /// The detectors the server can run, as `GET /analysis/detectors`
    /// lists them: id, label, description, available (true or a reason),
    /// params.
    pub fn detectors(&self) -> Result<Vec<Value>> {
        let v: Value = self.req("GET", "/analysis/detectors", None)?;
        Ok(v["detectors"].as_array().cloned().unwrap_or_default())
    }

    /// (Administrators) download models onto the server; returns the job.
    pub fn download_models(&self, names: &[String]) -> Result<JobStatus> {
        self.req(
            "POST",
            "/analysis/models/download",
            Some(json!({ "models": names })),
        )
    }

    /// Start a detection (`kind: "detect"`) or measuring (`"measure"`) job
    /// on a project slide; the server stores the results with the slide.
    pub fn start_analysis(&self, project: &str, slide: &str, body: Value) -> Result<JobStatus> {
        self.req(
            "POST",
            &format!("/projects/{}/slides/{}/analysis", seg(project), seg(slide)),
            Some(body),
        )
    }

    pub fn job(&self, id: &str) -> Result<JobStatus> {
        self.req("GET", &format!("/jobs/{}", seg(id)), None)
    }

    pub fn cancel_job(&self, id: &str) -> Result<JobStatus> {
        self.req(
            "POST",
            &format!("/jobs/{}/cancel", seg(id)),
            Some(json!({})),
        )
    }

    /// The user's jobs, newest first; `active` keeps only unfinished ones.
    pub fn jobs(&self, active: bool) -> Result<Vec<JobStatus>> {
        self.req(
            "GET",
            if active { "/jobs?active=true" } else { "/jobs" },
            None,
        )
    }

    /// The studies of the project's DICOM archive, as DICOM JSON, with what
    /// each says it is of.
    pub fn scan_studies(&self, project: &str) -> Result<Vec<Value>> {
        let path = format!(
            "/projects/{}/dicomweb/studies?includefield=00081030",
            seg(project)
        );
        let bytes = self.raw("GET", &path, None)?;
        // None is an empty answer.
        if bytes.is_empty() {
            return Ok(Vec::new());
        }
        parse(&bytes)
    }

    /// The project's findings, and whether the user may add one.
    pub fn findings(&self, project: &str) -> Result<Value> {
        self.req("GET", &format!("/projects/{}/findings", seg(project)), None)
    }

    /// Add a finding: its name, colour and marks.
    pub fn add_finding(&self, project: &str, finding: Value) -> Result<Value> {
        let path = format!("/projects/{}/findings", seg(project));
        self.req("POST", &path, Some(finding))
    }

    /// Replace a finding's name, colour and marks, from its `revision`.
    pub fn change_finding(
        &self,
        project: &str,
        id: &str,
        revision: u64,
        finding: Value,
    ) -> Result<Value> {
        let path = format!("/projects/{}/findings/{}", seg(project), seg(id));
        let body = json!({ "base_revision": revision, "finding": finding });
        self.req("PUT", &path, Some(body))
    }

    pub fn delete_finding(&self, project: &str, id: &str) -> Result<()> {
        let path = format!("/projects/{}/findings/{}", seg(project), seg(id));
        self.unit("DELETE", &path, None)
    }

    /// Look for a finding on another CT of the patient, as a job. `body`:
    /// `mark`, `study` and `series`, each optional.
    pub fn carry_finding(&self, project: &str, id: &str, body: Value) -> Result<JobStatus> {
        let path = format!("/projects/{}/findings/{}/carry", seg(project), seg(id));
        self.req("POST", &path, Some(body))
    }

    /// Count, classes and measurement statistics of a slide's detections.
    pub fn detections_summary(&self, project: &str, slide: &str) -> Result<Value> {
        self.req(
            "GET",
            &format!(
                "/projects/{}/slides/{}/detections/summary",
                seg(project),
                seg(slide)
            ),
            None,
        )
    }

    // ---- administration ----

    pub fn users(&self) -> Result<Vec<User>> {
        self.req("GET", "/users", None)
    }

    pub fn create_user(&self, login: &str, password: &str, admin: bool) -> Result<User> {
        self.req(
            "POST",
            "/users",
            Some(json!({ "login": login, "password": password, "admin": admin })),
        )
    }

    pub fn groups(&self) -> Result<Vec<Group>> {
        self.req("GET", "/groups", None)
    }

    pub fn create_group(&self, name: &str, level: PermissionLevel) -> Result<Group> {
        self.req(
            "POST",
            "/groups",
            Some(json!({ "name": name, "level": level })),
        )
    }

    pub fn set_group_level(&self, group: i64, level: PermissionLevel) -> Result<Group> {
        self.req(
            "PATCH",
            &format!("/groups/{group}"),
            Some(json!({ "level": level })),
        )
    }

    pub fn members(&self, group: i64) -> Result<Vec<Member>> {
        self.req("GET", &format!("/groups/{group}/members"), None)
    }

    pub fn set_member(&self, group: i64, login: &str, role: GroupRole) -> Result<()> {
        self.unit(
            "PUT",
            &format!("/groups/{group}/members/{}", seg(login)),
            Some(json!({ "role": role })),
        )
    }

    pub fn remove_member(&self, group: i64, login: &str) -> Result<()> {
        self.unit(
            "DELETE",
            &format!("/groups/{group}/members/{}", seg(login)),
            None,
        )
    }

    fn p(project: &str) -> String {
        format!("/projects/{}", seg(project))
    }

    fn s(project: &str, slide: &str) -> String {
        format!("/projects/{}/slides/{}", seg(project), seg(slide))
    }
}

pub(crate) fn client_name() -> String {
    let os = if cfg!(target_arch = "wasm32") {
        "the web"
    } else {
        std::env::consts::OS
    };
    format!("Patina {} on {os}", env!("CARGO_PKG_VERSION"))
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl ProjectStore for ServerStore {
    fn phi_rules(&self) -> Option<patina_core::phi_rules::Current> {
        self.phi_rules.clone()
    }

    fn display_name(&self) -> &str {
        &self.name
    }

    async fn list_projects(&self) -> Result<Vec<ProjectInfo>> {
        Ok(self
            .server_projects()?
            .into_iter()
            .map(|p| p.info)
            .collect())
    }

    async fn project_info(&self, project: &ProjectId) -> Result<Option<ProjectInfo>> {
        let listed = self.list_projects().await?;
        if let Some(p) = listed.into_iter().find(|p| p.id == *project) {
            return Ok(Some(p));
        }
        // A view-only site does not list the pages of its data catalog.
        match self.req::<ServerProject>("GET", &Self::p(project), None) {
            Ok(p) => Ok(Some(p.info)),
            Err(PatinaError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn list_slides(&self, project: &ProjectId) -> Result<Vec<SlideRef>> {
        let mut v: Vec<SlideRef> = self
            .req_a("GET", &format!("{}/slides", Self::p(project)), None)
            .await?;
        for s in &mut v {
            self.absolute(&mut s.uri);
        }
        Ok(v)
    }

    async fn load_annotations(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<AnnotationSet> {
        self.req_a(
            "GET",
            &format!("{}/annotations", Self::s(project, slide)),
            None,
        )
        .await
    }

    async fn save_annotations(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        features: Value,
        base_revision: u64,
    ) -> Result<u64> {
        let r: Saved = self
            .req_a(
                "PUT",
                &format!("{}/annotations", Self::s(project, slide)),
                Some(json!({ "features": features, "base_revision": base_revision })),
            )
            .await?;
        Ok(r.revision)
    }

    async fn load_notes(&self, project: &ProjectId, slide: &SlideId) -> Result<Option<String>> {
        let body = self
            .raw_a("GET", &format!("{}/notes", Self::s(project, slide)), None)
            .await?;
        Ok((!body.is_empty())
            .then(|| String::from_utf8(body).map_err(|e| PatinaError::Backend(e.to_string())))
            .transpose()?)
    }

    /// The server changes notes one op at a time (see `apply_notes`), so
    /// two windows posting at once don't overwrite each other.
    async fn save_notes(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _json: Option<String>,
    ) -> Result<()> {
        Err(PatinaError::Unsupported(
            "replacing a server slide's notes whole; change them one at a time".into(),
        ))
    }

    async fn apply_notes(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        op: &patina_core::notes::Op,
        who: &patina_core::notes::Author,
        _now: Option<String>,
    ) -> Result<(patina_core::notes::Applied, String)> {
        let mut body = serde_json::to_value(op).map_err(|e| PatinaError::Backend(e.to_string()))?;
        if !who.by_person {
            body["via"] = json!("agent");
            body["agent"] = json!(who.name);
        }
        let v: Value = self
            .req_a(
                "POST",
                &format!("{}/notes", Self::s(project, slide)),
                Some(body),
            )
            .await?;
        let applied = serde_json::from_value(v["applied"].clone())
            .map_err(|e| PatinaError::Backend(e.to_string()))?;
        Ok((applied, v["notes"].to_string()))
    }

    async fn notes_rev(&self, project: &ProjectId, slide: &SlideId) -> Result<u64> {
        let v: Value = self
            .req_a(
                "GET",
                &format!("{}/notes/rev", Self::s(project, slide)),
                None,
            )
            .await?;
        Ok(v["rev"].as_u64().unwrap_or(0))
    }

    async fn save_annotations_via(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        features: Value,
        base_revision: u64,
        via: Option<&str>,
    ) -> Result<u64> {
        let r: Saved = self
            .req_a(
                "PUT",
                &format!("{}/annotations", Self::s(project, slide)),
                Some(json!({ "features": features, "base_revision": base_revision, "via": via })),
            )
            .await?;
        Ok(r.revision)
    }

    async fn update_project(
        &self,
        project: &ProjectId,
        name: Option<String>,
        description: Option<String>,
    ) -> Result<ProjectInfo> {
        let p: ServerProject = self
            .req_a(
                "PATCH",
                &Self::p(project),
                Some(json!({ "name": name, "description": description })),
            )
            .await?;
        Ok(p.info)
    }

    async fn list_datasets(&self, project: &ProjectId) -> Result<Vec<Dataset>> {
        self.req_a("GET", &format!("{}/datasets", Self::p(project)), None)
            .await
    }

    async fn create_dataset(
        &self,
        project: &ProjectId,
        name: &str,
        description: &str,
    ) -> Result<Dataset> {
        self.req_a(
            "POST",
            &format!("{}/datasets", Self::p(project)),
            Some(json!({ "name": name, "description": description })),
        )
        .await
    }

    async fn update_dataset(
        &self,
        project: &ProjectId,
        dataset: &DatasetId,
        name: Option<String>,
        description: Option<String>,
    ) -> Result<Dataset> {
        self.req_a(
            "PATCH",
            &format!("{}/datasets/{}", Self::p(project), seg(dataset)),
            Some(json!({ "name": name, "description": description })),
        )
        .await
    }

    async fn delete_dataset(&self, project: &ProjectId, dataset: &DatasetId) -> Result<()> {
        self.unit_a(
            "DELETE",
            &format!("{}/datasets/{}", Self::p(project), seg(dataset)),
            None,
        )
        .await
    }

    async fn register_slides(
        &self,
        project: &ProjectId,
        req: &patina_core::setup::RegisterRequest,
    ) -> Result<patina_core::setup::RegisterResult> {
        patina_core::setup::check_request(req)?;
        self.req_a(
            "POST",
            &format!("{}/slides/register", Self::p(project)),
            Some(serde_json::to_value(req).map_err(|e| PatinaError::Backend(e.to_string()))?),
        )
        .await
    }

    async fn phi_states(&self, project: &ProjectId) -> Result<Vec<patina_core::setup::PhiStatus>> {
        self.req_a("GET", &format!("{}/phi", Self::p(project)), None)
            .await
    }

    async fn set_phi(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        state: &str,
        reason: &str,
    ) -> Result<usize> {
        let c: Count = self
            .req_a(
                "PUT",
                &format!("{}/phi", Self::p(project)),
                Some(json!({ "slides": slides, "state": state, "reason": reason })),
            )
            .await?;
        Ok(c.count)
    }

    async fn phi_values(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<std::collections::BTreeMap<String, String>> {
        let v: serde_json::Value = self
            .req_a(
                "GET",
                &format!("{}/review/values?slide={}", Self::p(project), seg(slide)),
                None,
            )
            .await?;
        Ok(serde_json::from_value(v["values"].clone()).unwrap_or_default())
    }

    async fn answer_phi(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        key: &str,
        answer: Option<patina_core::review_sheet::Answer>,
    ) -> Result<bool> {
        let _: serde_json::Value = self
            .req_a(
                "POST",
                &format!("{}/review/answer", Self::p(project)),
                Some(json!({ "slide": slide, "key": key, "answer": answer.map(|a| a.id()) })),
            )
            .await?;
        Ok(true)
    }

    async fn withdraw_phi(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        reason: &str,
    ) -> Result<Option<String>> {
        let v: serde_json::Value = self
            .req_a(
                "POST",
                &format!("{}/review/withdraw", Self::p(project)),
                Some(json!({ "slide": slide, "reason": reason })),
            )
            .await?;
        Ok(v["phi"].as_str().map(str::to_owned))
    }

    async fn second_check_phi(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        verdict: patina_core::review_sheet::Verdict,
        note: Option<String>,
    ) -> Result<Option<String>> {
        let v: serde_json::Value = self
            .req_a(
                "POST",
                &format!("{}/review/second-check", Self::p(project)),
                Some(json!({ "slide": slide, "verdict": verdict, "note": note })),
            )
            .await?;
        Ok(v["phi"].as_str().map(str::to_owned))
    }

    async fn make_deid_copy(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<serde_json::Value> {
        self.req_a(
            "POST",
            &format!("{}/review/copy", Self::p(project)),
            Some(json!({ "slide": slide })),
        )
        .await
    }

    async fn sign_off_phi(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        note: Option<String>,
    ) -> Result<String> {
        let v: serde_json::Value = self
            .req_a(
                "POST",
                &format!("{}/review/sign-off", Self::p(project)),
                Some(json!({ "slide": slide, "note": note })),
            )
            .await?;
        Ok(v["phi"].as_str().unwrap_or_default().to_owned())
    }

    async fn sign_off_clean_phi(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        note: Option<String>,
    ) -> Result<serde_json::Value> {
        self.req_a(
            "POST",
            &format!("{}/review/sign-off-clean", Self::p(project)),
            Some(json!({ "slides": slides, "note": note })),
        )
        .await
    }

    async fn approve_case_phi(
        &self,
        project: &ProjectId,
        case: &str,
        slides: &[SlideId],
        note: Option<String>,
    ) -> Result<serde_json::Value> {
        self.req_a(
            "POST",
            &format!("{}/review/approve-case", Self::p(project)),
            Some(json!({ "case": case, "slides": slides, "note": note })),
        )
        .await
    }

    async fn link_slides(
        &self,
        project: &ProjectId,
        dataset: &DatasetId,
        slides: &[SlideId],
    ) -> Result<usize> {
        let c: Count = self
            .req_a(
                "POST",
                &format!("{}/datasets/{}/link", Self::p(project), seg(dataset)),
                Some(json!({ "slides": slides })),
            )
            .await?;
        Ok(c.count)
    }

    async fn unlink_slides(
        &self,
        project: &ProjectId,
        dataset: &DatasetId,
        slides: &[SlideId],
    ) -> Result<usize> {
        let c: Count = self
            .req_a(
                "POST",
                &format!("{}/datasets/{}/unlink", Self::p(project), seg(dataset)),
                Some(json!({ "slides": slides })),
            )
            .await?;
        Ok(c.count)
    }

    async fn add_slide(&self, project: &ProjectId, slide: NewSlide) -> Result<SlideId> {
        let c: Created = self
            .req_a(
                "POST",
                &format!("{}/slides", Self::p(project)),
                Some(serde_json::to_value(&slide).map_err(http_err)?),
            )
            .await?;
        Ok(c.id)
    }

    async fn get_slide(&self, project: &ProjectId, slide: &SlideId) -> Result<Slide> {
        let mut s: Slide = self.req_a("GET", &Self::s(project, slide), None).await?;
        self.absolute(&mut s.uri);
        Ok(s)
    }

    async fn query_slides(&self, project: &ProjectId, query: &SlideQuery) -> Result<Vec<Slide>> {
        let path = format!("{}/slides/query", Self::p(project));
        let mut v: Vec<Slide> = if self.anonymous {
            // A view-only site holds one answer, every slide; filter here.
            query.apply(self.req_a("GET", &path, None).await?)
        } else {
            self.req_a(
                "POST",
                &path,
                Some(serde_json::to_value(query).map_err(http_err)?),
            )
            .await?
        };
        if self.public_site && !self.anonymous {
            // Its published projects answer with every slide; filtering
            // the person's own again changes nothing.
            v = query.apply(v);
        }
        for s in &mut v {
            self.absolute(&mut s.uri);
        }
        Ok(v)
    }

    async fn update_slide(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        update: SlideUpdate,
    ) -> Result<Slide> {
        let mut s: Slide = self
            .req_a(
                "PATCH",
                &Self::s(project, slide),
                Some(serde_json::to_value(&update).map_err(http_err)?),
            )
            .await?;
        self.absolute(&mut s.uri);
        Ok(s)
    }

    async fn remove_slides(&self, project: &ProjectId, slides: &[SlideId]) -> Result<usize> {
        let c: Count = self
            .req_a(
                "POST",
                &format!("{}/slides/remove", Self::p(project)),
                Some(json!({ "slides": slides })),
            )
            .await?;
        Ok(c.count)
    }

    async fn list_clinical(&self, project: &ProjectId) -> Result<Vec<Table>> {
        self.req_a("GET", &format!("{}/clinical", Self::p(project)), None)
            .await
    }

    /// The server knows the scans in its own archive too.
    async fn list_patients(&self, project: &ProjectId) -> Result<Vec<Patient>> {
        #[derive(serde::Deserialize)]
        struct Found {
            shown: Vec<Patient>,
        }
        let found: Found = self
            .req_a(
                "POST",
                &format!("{}/patient-data/find", Self::p(project)),
                Some(serde_json::json!({ "limit": u32::MAX })),
            )
            .await?;
        Ok(found.shown)
    }

    /// The server knows which projects the person may see.
    async fn patients_across(&self) -> Result<(Vec<Patient>, Vec<Place>)> {
        #[derive(serde::Deserialize)]
        struct Covered {
            read: Vec<Place>,
            failed: Vec<String>,
        }
        #[derive(serde::Deserialize)]
        struct Found {
            shown: Vec<Patient>,
            projects: Covered,
        }
        let all = serde_json::json!({ "limit": u32::MAX });
        let found: Found = self.req_a("POST", "/patient-data/find", Some(all)).await?;
        if !found.projects.failed.is_empty() {
            return Err(PatinaError::Backend(format!(
                "the server could not read the patients of {} of its projects",
                found.projects.failed.len()
            )));
        }
        Ok((found.shown, found.projects.read))
    }

    async fn save_clinical(&self, project: &ProjectId, table: &Table) -> Result<Table> {
        table.check().map_err(PatinaError::Backend)?;
        let body = serde_json::to_value(table).map_err(|e| PatinaError::Backend(e.to_string()))?;
        self.req_a(
            "PUT",
            &format!("{}/clinical/{}", Self::p(project), seg(&table.id)),
            Some(body),
        )
        .await
    }

    async fn delete_clinical(&self, project: &ProjectId, id: &str) -> Result<()> {
        self.unit_a(
            "DELETE",
            &format!("{}/clinical/{}", Self::p(project), seg(id)),
            None,
        )
        .await
    }

    async fn list_scans(&self, project: &ProjectId) -> Result<Vec<ScanSet>> {
        self.req_a("GET", &format!("{}/scans", Self::p(project)), None)
            .await
    }

    async fn save_scans(&self, project: &ProjectId, set: &ScanSet) -> Result<ScanSet> {
        set.check().map_err(PatinaError::Backend)?;
        let body = serde_json::to_value(set).map_err(|e| PatinaError::Backend(e.to_string()))?;
        self.req_a(
            "PUT",
            &format!("{}/scans/{}", Self::p(project), seg(&set.catalog)),
            Some(body),
        )
        .await
    }

    async fn delete_scans(&self, project: &ProjectId, catalog: &str) -> Result<()> {
        self.unit_a(
            "DELETE",
            &format!("{}/scans/{}", Self::p(project), seg(catalog)),
            None,
        )
        .await
    }

    async fn list_tags(&self, project: &ProjectId) -> Result<Vec<Tag>> {
        self.req_a("GET", &format!("{}/tags", Self::p(project)), None)
            .await
    }

    async fn update_tag(
        &self,
        project: &ProjectId,
        tag: &str,
        name: Option<String>,
        description: Option<String>,
        colour: Option<Option<String>>,
    ) -> Result<Tag> {
        let mut body = json!({ "name": name, "description": description });
        if let Some(c) = colour {
            body["colour"] = c.map_or(Value::Null, Value::String);
        }
        self.req_a(
            "PATCH",
            &format!("{}/tags/{}", Self::p(project), seg(tag)),
            Some(body),
        )
        .await
    }

    async fn delete_tag(&self, project: &ProjectId, tag: &str) -> Result<()> {
        self.unit_a(
            "DELETE",
            &format!("{}/tags/{}", Self::p(project), seg(tag)),
            None,
        )
        .await
    }

    async fn tag_slides(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        add: &[String],
        remove: &[String],
    ) -> Result<()> {
        self.unit_a(
            "POST",
            &format!("{}/tags/apply", Self::p(project)),
            Some(json!({ "slides": slides, "add": add, "remove": remove })),
        )
        .await
    }

    async fn set_metadata(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        source: &str,
        pairs: &[(String, String)],
    ) -> Result<()> {
        self.unit_a(
            "POST",
            &format!("{}/metadata/set", Self::p(project)),
            Some(json!({ "slides": slides, "source": source, "pairs": pairs })),
        )
        .await
    }

    async fn remove_metadata(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        source: Option<&str>,
        keys: &[String],
    ) -> Result<usize> {
        let c: Count = self
            .req_a(
                "POST",
                &format!("{}/metadata/remove", Self::p(project)),
                Some(json!({ "slides": slides, "source": source, "keys": keys })),
            )
            .await?;
        Ok(c.count)
    }

    async fn replace_metadata_source(
        &self,
        project: &ProjectId,
        source: &str,
        rows: &[(SlideId, Vec<(String, String)>)],
    ) -> Result<()> {
        self.unit_a(
            "PUT",
            &format!("{}/metadata/sources/{}", Self::p(project), seg(source)),
            Some(json!({ "rows": rows })),
        )
        .await
    }

    async fn load_display(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Option<DisplaySettings>> {
        self.req_a("GET", &format!("{}/display", Self::s(project, slide)), None)
            .await
    }

    async fn save_display(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        settings: Option<&DisplaySettings>,
    ) -> Result<()> {
        self.unit_a(
            "PUT",
            &format!("{}/display", Self::p(project)),
            Some(json!({ "slides": slides, "settings": settings })),
        )
        .await
    }

    async fn slide_opened(&self, project: &ProjectId, slide: &SlideId) -> Result<()> {
        self.unit_a("POST", &format!("{}/opened", Self::s(project, slide)), None)
            .await
    }

    async fn thumbnail(&self, project: &ProjectId, slide: &SlideId) -> Result<Option<Vec<u8>>> {
        match self
            .raw_a(
                "GET",
                &format!("{}/thumbnail", Self::s(project, slide)),
                None,
            )
            .await
        {
            Ok(png) => Ok(Some(png)),
            Err(PatinaError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn set_thumbnail(&self, project: &ProjectId, slide: &SlideId, png: &[u8]) -> Result<()> {
        let url = format!("{}/api/v1{}/thumbnail", self.base, Self::s(project, slide));
        call(
            &self.agent,
            "PUT",
            &url,
            Some(&self.token),
            Some(png.to_vec()),
            "image/png",
        )?;
        Ok(())
    }

    async fn load_detections(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Option<Vec<u8>>> {
        match self
            .raw_a(
                "GET",
                &format!("{}/detections", Self::s(project, slide)),
                None,
            )
            .await
        {
            // The server answers 204 when there are none (older ones 404).
            Ok(data) if data.is_empty() => Ok(None),
            Ok(data) => Ok(Some(data)),
            Err(PatinaError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn detections_url(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        part: DetectionPart,
    ) -> Option<String> {
        // A token can't ride on a plain URL; the browser's cookie can.
        self.token.is_empty().then(|| {
            format!(
                "{}/api/v1{}/detections?{}",
                self.base,
                Self::s(project, slide),
                part.query()
            )
        })
    }

    async fn load_detection_part(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        part: DetectionPart,
    ) -> Result<Option<Vec<u8>>> {
        match self
            .raw_a(
                "GET",
                &format!("{}/detections?{}", Self::s(project, slide), part.query()),
                None,
            )
            .await
        {
            Ok(data) if data.is_empty() => Ok(None),
            Ok(data) => Ok(Some(data)),
            // Older servers and snapshots have no parts.
            Err(PatinaError::NotFound(_) | PatinaError::Unsupported(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn load_gene_list(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Option<Vec<u8>>> {
        match self
            .raw_a("GET", &format!("{}/genes", Self::s(project, slide)), None)
            .await
        {
            Ok(data) => Ok(Some(data)),
            // Servers keep only the genes someone coloured by.
            Err(PatinaError::NotFound(_) | PatinaError::Unsupported(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn load_gene_counts(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        f: usize,
    ) -> Result<Vec<u8>> {
        let path = format!("{}/genes/{f}", Self::s(project, slide));
        self.raw_a("GET", &path, None).await
    }

    async fn save_detections(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        data: Option<Vec<u8>>,
    ) -> Result<()> {
        let url = format!("{}/api/v1{}/detections", self.base, Self::s(project, slide));
        let method = if data.is_some() { "PUT" } else { "DELETE" };
        call(
            &self.agent,
            method,
            &url,
            Some(&self.token),
            data,
            "application/octet-stream",
        )?;
        Ok(())
    }

    async fn save_detections_if_match(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        data: Option<Vec<u8>>,
        expected: Option<&str>,
    ) -> Result<()> {
        let mut url = format!(
            "{}/api/v1{}/detections?if_match=",
            self.base,
            Self::s(project, slide)
        );
        if let Some(fp) = expected {
            url.push_str(fp);
        }
        let method = if data.is_some() { "PUT" } else { "DELETE" };
        call(
            &self.agent,
            method,
            &url,
            Some(&self.token),
            data,
            "application/octet-stream",
        )?;
        Ok(())
    }

    fn detections_limit(&self) -> Option<u64> {
        // What one request may bring there, and one answer back.
        Some(match self.max_request_bytes {
            0 => patina_core::MOST_SENT,
            most => most.min(patina_core::MOST_SENT),
        })
    }

    async fn list_predictions(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Vec<patina_core::PredictionSummary>> {
        match self
            .req_a(
                "GET",
                &format!("{}/predictions", Self::s(project, slide)),
                None,
            )
            .await
        {
            Ok(v) => Ok(v),
            // Older servers without prediction layers answer 404.
            Err(PatinaError::NotFound(_)) => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    fn predictions_url(&self, project: &ProjectId, slide: &SlideId) -> Option<String> {
        self.token.is_empty().then(|| {
            format!(
                "{}/api/v1{}/predictions",
                self.base,
                Self::s(project, slide)
            )
        })
    }

    async fn load_prediction(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        layer_id: &str,
    ) -> Result<Option<Vec<u8>>> {
        let path = format!("{}/predictions/{}", Self::s(project, slide), seg(layer_id));
        match self.raw_a("GET", &path, None).await {
            Ok(data) if data.is_empty() => Ok(None),
            Ok(data) => Ok(Some(data)),
            Err(PatinaError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn save_prediction(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        layer_id: &str,
        data: Option<Vec<u8>>,
    ) -> Result<()> {
        let url = format!(
            "{}/api/v1{}/predictions/{}",
            self.base,
            Self::s(project, slide),
            seg(layer_id)
        );
        let method = if data.is_some() { "PUT" } else { "DELETE" };
        call(
            &self.agent,
            method,
            &url,
            Some(&self.token),
            data,
            "application/octet-stream",
        )?;
        Ok(())
    }

    async fn list_trash(&self, project: &ProjectId) -> Result<Vec<TrashEntry>> {
        self.req_a("GET", &format!("{}/trash", Self::p(project)), None)
            .await
    }

    async fn restore(&self, project: &ProjectId, entry: &str) -> Result<Restored> {
        self.req_a(
            "POST",
            &format!("{}/trash/{entry}/restore", Self::p(project)),
            None,
        )
        .await
    }

    async fn relink(&self, project: &ProjectId, from: &str, to: &str) -> Result<usize> {
        let c: Count = self
            .req_a(
                "POST",
                &format!("{}/relink", Self::p(project)),
                Some(json!({ "from": from, "to": to })),
            )
            .await?;
        Ok(c.count)
    }

    async fn access(&self, project: &ProjectId) -> Result<Access> {
        self.req_a("GET", &format!("{}/access", Self::p(project)), None)
            .await
    }

    async fn annotation_revisions(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Vec<RevisionInfo>> {
        self.req_a(
            "GET",
            &format!("{}/annotations/revisions", Self::s(project, slide)),
            None,
        )
        .await
    }

    async fn annotations_at(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        revision: u64,
    ) -> Result<AnnotationSet> {
        self.req_a(
            "GET",
            &format!(
                "{}/annotations/revisions/{revision}",
                Self::s(project, slide)
            ),
            None,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::status_error;

    #[test]
    fn segments_are_encoded() {
        assert_eq!(seg("H&E slides/1"), "H%26E%20slides%2F1");
        assert_eq!(seg("abc-1.2_~"), "abc-1.2_~");
    }

    #[test]
    fn errors_map_back() {
        assert!(
            matches!(status_error(403, r#"{"error":"forbidden","message":"no"}"#), PatinaError::Forbidden(m) if m == "no")
        );
        assert!(matches!(
            status_error(
                409,
                r#"{"error":"conflict","message":"x","expected":1,"actual":2}"#
            ),
            PatinaError::Conflict {
                expected: 1,
                actual: 2
            }
        ));
        // Refused for good, unlike a server that is down.
        assert!(
            matches!(status_error(400, r#"{"error":"bad request","message":"no"}"#), PatinaError::Invalid(m) if m == "no")
        );
        assert!(matches!(status_error(502, ""), PatinaError::Backend(_)));
        assert!(matches!(status_error(401, "plain"), PatinaError::Unauthorized(m) if m == "plain"));
    }
}
