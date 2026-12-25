//! The servers the app knows: signed-in Patina servers, kept between runs,
//! and the one `patina serve` runs on this computer.
//!
//! Each saved server is a URL and a login in `servers.json` in Patina's
//! settings folder; its sign-in token is kept in the operating system's
//! credential store (see [`crate::keychain`]), or in `servers.json`,
//! readable only by the user, where there is none. Connections are made on
//! worker threads, so an unreachable server never holds up the window.
//!
//! Signing in is with a password, or with single sign-on: the system
//! browser and a loopback redirect, or, with no browser at hand, a device
//! code typed into a browser elsewhere.

use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use patina_remote::ConnectOptions;
use patina_remote::ServerStore;
use patina_remote::store::ServerProject;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::loader::Job;

/// Where `patina serve` listens unless told otherwise.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub const LOCAL_URL: &str = "http://127.0.0.1:7272";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Saved {
    url: String,
    login: String,
    #[serde(default)]
    name: String,
    /// Empty when the token is in the credential store.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    token: String,
    /// A view-only site: opened with no sign-in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    anonymous: bool,
}

/// A single sign-on waiting for the person.
#[derive(Debug, Clone)]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub enum Waiting {
    /// Signing in in the system browser.
    Browser { url: String },
    /// Typing `code` at `uri` in any browser.
    Device {
        code: String,
        uri: String,
        complete: String,
    },
}

/// One server in the source list.
pub struct ServerEntry {
    pub url: String,
    /// The server's own name, once connected.
    pub name: String,
    pub login: String,
    /// The `patina serve` server on this computer, signed in with its
    /// token file rather than a password.
    pub local: bool,
    pub store: Option<Arc<ServerStore>>,
    pub error: Option<String>,
    pub projects: Vec<ServerProject>,
    /// The signed-in user's My work on this server (none from a server
    /// without workflows).
    pub work: Option<patina_core::work::MyWork>,
    /// What the server's own Home page (`/home`) shows: the slide to
    /// continue with, recent slides and reader studies. One model for the
    /// app's Home and the server's.
    pub home: Option<patina_core::home::HomeSummary>,
    /// The owner's progress window for one project, while open.
    pub progress: Option<crate::work_ui::Progress>,
    /// A single sign-on in progress.
    pub waiting: Option<Waiting>,
    /// The server's terms of use, while they wait to be accepted: nothing
    /// else on the server works until they are.
    pub terms: Option<patina_remote::store::Terms>,
    connecting: Option<Job<Result<ServerStore, String>>>,
}

impl ServerEntry {
    fn new(url: String, login: String) -> Self {
        Self {
            url,
            name: String::new(),
            login,
            local: false,
            store: None,
            error: None,
            projects: Vec::new(),
            work: None,
            home: None,
            progress: None,
            waiting: None,
            terms: None,
            connecting: None,
        }
    }

    pub fn connecting(&self) -> bool {
        self.connecting.is_some()
    }

    pub fn label(&self) -> String {
        if !self.name.is_empty() {
            self.name.clone()
        } else {
            self.url.clone()
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "url": self.url,
            "name": self.label(),
            "login": self.login,
            "local": self.local,
            "signed_in": self.store.is_some(),
            "read_only": self.store.as_ref().is_some_and(|s| s.read_only()),
            "anonymous": self.store.as_ref().is_some_and(|s| s.is_anonymous()),
            "connecting": self.connecting(),
            "error": self.error,
            "projects": self.projects.len(),
            "terms": self.terms.as_ref().map(|t| json!({
                "version": t.version,
                "title": t.title,
                "text": t.markdown,
            })),
            "waiting": match &self.waiting {
                None => Value::Null,
                Some(Waiting::Browser { url }) => json!({ "browser": url }),
                Some(Waiting::Device { code, uri, complete }) => json!({
                    "user_code": code,
                    "verification_uri": uri,
                    "verification_uri_complete": complete,
                }),
            },
        })
    }

    fn refresh_projects(&mut self) {
        let Some(s) = self.store.clone() else {
            return;
        };
        if self.terms.is_some() {
            return;
        }
        match s.server_projects() {
            Ok(p) => {
                self.projects = p;
                self.error = None;
            }
            Err(e) => {
                // New terms since signing in: show them rather than the
                // refusal.
                if let Ok(me) = s.fetch_me()
                    && me.terms_pending().is_some()
                {
                    self.load_terms(&s);
                    return;
                }
                self.error = Some(e.to_string());
            }
        }
        // A visitor has no cases and no Home of their own to ask for.
        if s.is_anonymous() {
            return;
        }
        self.work = s.my_work().ok();
        self.home = s.home().ok();
    }

    /// Fetch the terms of use to show.
    fn load_terms(&mut self, s: &ServerStore) {
        match s.terms() {
            Ok(t) => {
                self.terms = Some(t);
                self.projects.clear();
                self.work = None;
                self.home = None;
                self.error = None;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    fn connected(&mut self, store: ServerStore) {
        self.name = patina_core::ProjectStore::display_name(&store).to_owned();
        self.login = store.login_name().to_owned();
        self.error = None;
        self.terms = None;
        if store.me().terms_pending().is_some() {
            self.load_terms(&store);
        }
        self.store = Some(Arc::new(store));
        self.refresh_projects();
    }
}

/// Every server the app knows.
#[derive(Default)]
pub struct Servers {
    pub entries: Vec<ServerEntry>,
    /// Settings folder; `None` keeps nothing between runs (tests).
    dir: Option<PathBuf>,
    /// Keep tokens in the credential store: only for the real settings
    /// folder, so tests with a temporary one leave the keychain alone.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    keychain: bool,
}

impl Servers {
    /// The name of a server's project, from its id.
    pub fn project_name(&self, id: &str) -> Option<&str> {
        let mut all = self.entries.iter().flat_map(|e| &e.projects);
        all.find(|p| p.info.id == id).map(|p| p.info.name.as_str())
    }

    /// The saved servers, and `patina serve`'s if it has a token file;
    /// each connects in the background.
    /// With `start_local`, `patina serve` is started in the background
    /// first when no server answers on [`LOCAL_URL`].
    pub fn load(dir: Option<&Path>, ctx: &egui::Context, start_local: bool) -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (dir, start_local);
            Self::browser(ctx)
        }
        #[cfg(not(target_arch = "wasm32"))]
        Self::load_saved(dir, ctx, start_local)
    }

    /// The browser build has one server, the one the page came from, and
    /// signs in with its session cookie (or a one-time code from a sign-in
    /// link in the page's `#sign-in=` fragment).
    #[cfg(target_arch = "wasm32")]
    fn browser(ctx: &egui::Context) -> Self {
        let url = patina_remote::http::page_origin().unwrap_or_default();
        let code = take_sign_in_code();
        let u = url.clone();
        let connecting = Job::spawn(ctx, move || {
            let Some(c) = code else {
                return ServerStore::browser_session(&u).map_err(|e| match e {
                    patina_core::PatinaError::Unauthorized(_) => {
                        // The server's own sign-in page (password managers
                        // fill it, and it lists the providers); it comes
                        // back here afterwards.
                        go_to_sign_in();
                        "Sign in to continue.".to_owned()
                    }
                    e => e.to_string(),
                });
            };
            match ServerStore::browser_code(&u, &c) {
                Ok(s) => Ok(s),
                // A spent link in a browser that is already signed in.
                Err(patina_core::PatinaError::Unauthorized(_)) => {
                    ServerStore::browser_session(&u).map_err(|_| SPENT_LINK.to_owned())
                }
                Err(e) => Err(e.to_string()),
            }
        });
        let mut e = ServerEntry::new(url, String::new());
        e.connecting = Some(connecting);
        Self {
            entries: vec![e],
            dir: None,
            keychain: false,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load_saved(dir: Option<&Path>, ctx: &egui::Context, start_local: bool) -> Self {
        let keychain = dir.is_some() && dir.map(Path::to_path_buf) == crate::default_config_dir();
        let mut s = Self {
            entries: Vec::new(),
            dir: dir.map(Path::to_path_buf),
            keychain,
        };
        let Some(dir) = dir else { return s };
        let saved: Vec<Saved> = std::fs::read_to_string(dir.join("servers.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let local_dir = dir.join("server");
        if start_local || local_dir.join("local-token").is_file() {
            let d = local_dir.clone();
            // 7272, or this profile's own port (PATINA_CONFIG_DIR).
            let addr = patina_server::local::addr_for(&local_dir);
            let url = format!("http://{addr}");
            let mut e = ServerEntry::new(url.clone(), String::new());
            e.name = "This computer's server".into();
            e.local = true;
            e.connecting = Some(Job::spawn(ctx, move || {
                if start_local {
                    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                    if patina_server::local::ensure_running(&exe, &d, addr)? {
                        log::info!("started this computer's Patina server on {url}");
                    }
                }
                ServerStore::local(&url, &d).map_err(|e| e.to_string())
            }));
            s.entries.push(e);
        }
        for sv in saved {
            if s.entries.iter().any(|e| e.url == sv.url) {
                continue;
            }
            if sv.anonymous {
                let mut e = ServerEntry::new(sv.url.clone(), String::new());
                e.name = sv.name;
                let url = sv.url;
                e.connecting = Some(Job::spawn(ctx, move || {
                    ServerStore::anonymous(&url, &ConnectOptions::default())
                        .map_err(|e| e.to_string())
                }));
                s.entries.push(e);
                continue;
            }
            let token = if !sv.token.is_empty() {
                Some(sv.token.clone())
            } else if s.keychain {
                crate::keychain::load(&sv.url, &sv.login)
            } else {
                None
            };
            let mut e = ServerEntry::new(sv.url.clone(), sv.login);
            e.name = sv.name;
            match token {
                Some(token) => {
                    let url = sv.url;
                    e.connecting = Some(Job::spawn(ctx, move || {
                        ServerStore::with_token(&url, &token, &ConnectOptions::default())
                            .map_err(|e| e.to_string())
                    }));
                }
                None => e.error = Some("Sign in again.".into()),
            }
            s.entries.push(e);
        }
        s
    }

    /// Collect finished connections. Returns true if anything changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        let mut save = false;
        for e in &mut self.entries {
            if let Some(r) = e.connecting.as_mut().and_then(Job::take) {
                e.connecting = None;
                changed = true;
                let sso = e.waiting.take().is_some();
                match r {
                    Ok(store) => {
                        e.connected(store);
                        save |= sso;
                    }
                    Err(err) => {
                        e.error = Some(if e.local {
                            format!("Not running. Start it with `patina serve`. ({err})")
                        } else {
                            err
                        })
                    }
                }
            }
        }
        if save {
            self.save();
        }
        changed
    }

    pub fn busy(&self) -> bool {
        self.entries.iter().any(ServerEntry::connecting)
    }

    /// A server by URL or name.
    pub fn find(&self, key: &str) -> Option<&ServerEntry> {
        let key = key.trim_end_matches('/');
        self.entries
            .iter()
            .find(|e| e.url == key || e.label().eq_ignore_ascii_case(key))
    }

    pub(crate) fn find_mut(&mut self, key: &str) -> Option<&mut ServerEntry> {
        let key = key.trim_end_matches('/');
        self.entries
            .iter_mut()
            .find(|e| e.url == key || e.label().eq_ignore_ascii_case(key))
    }

    /// The first signed-in server's address and token (in the browser,
    /// this page's server, signed in with its cookie).
    pub fn first_signed_in(&self) -> Result<(String, String), String> {
        self.entries
            .iter()
            .find_map(|e| e.store.as_ref())
            .map(|s| (s.url().to_owned(), s.token().to_owned()))
            .ok_or_else(|| "not signed in to any server".to_owned())
    }

    /// A signed-in server's store.
    pub fn store(&self, key: &str) -> Result<Arc<ServerStore>, String> {
        let e = self
            .find(key)
            .ok_or_else(|| format!("no server {key}; sign in first"))?;
        e.store.clone().ok_or_else(|| match &e.error {
            Some(err) => format!("not signed in to {}: {err}", e.label()),
            None => format!("not signed in to {}", e.label()),
        })
    }

    /// Sign in with a password, and remember the server.
    pub fn sign_in(
        &mut self,
        url: &str,
        login: &str,
        password: &str,
    ) -> Result<&ServerEntry, String> {
        let url = normalise(url)?;
        #[cfg(not(target_arch = "wasm32"))]
        let store = ServerStore::login(&url, login, password, &ConnectOptions::default());
        // The page may only talk to its own server, which sets a cookie.
        #[cfg(target_arch = "wasm32")]
        let store = ServerStore::browser_login(&url, login, password);
        let store = store.map_err(|e| e.to_string())?;
        let i = self.entry_index(&url, login);
        self.entries[i].connecting = None;
        self.entries[i].waiting = None;
        self.entries[i].connected(store);
        self.save();
        Ok(&self.entries[i])
    }

    /// Sign in as a new guest (a server with `[guests]`). The browser build
    /// uses the server's own sign-in page, which has the guest button.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn sign_in_guest(&mut self, url: &str) -> Result<&ServerEntry, String> {
        let url = normalise(url)?;
        let store =
            ServerStore::guest(&url, &ConnectOptions::default()).map_err(|e| e.to_string())?;
        let login = store.login_name().to_owned();
        let i = self.entry_index(&url, &login);
        self.entries[i].login = login;
        self.entries[i].connecting = None;
        self.entries[i].waiting = None;
        self.entries[i].connected(store);
        self.save();
        Ok(&self.entries[i])
    }

    /// Open a view-only site, which has no sign-in, and remember it.
    pub fn open_view_only(&mut self, url: &str) -> Result<&ServerEntry, String> {
        let url = normalise(url)?;
        let store = ServerStore::anonymous(&url, &patina_remote::ConnectOptions::default())
            .map_err(|e| e.to_string())?;
        let i = self.entry_index(&url, "");
        self.entries[i].connecting = None;
        self.entries[i].waiting = None;
        self.entries[i].connected(store);
        self.save();
        Ok(&self.entries[i])
    }

    /// The entry for `url`, added if new.
    fn entry_index(&mut self, url: &str, login: &str) -> usize {
        match self.entries.iter().position(|e| e.url == url) {
            Some(i) => i,
            None => {
                self.entries
                    .push(ServerEntry::new(url.to_owned(), login.to_owned()));
                self.entries.len() - 1
            }
        }
    }

    /// What a server offers for signing in: its name, the methods, and its
    /// single sign-on providers.
    pub fn sign_in_methods(url: &str) -> Result<Value, String> {
        let url = normalise(url)?;
        let info = patina_remote::server_info(&url, &patina_remote::ConnectOptions::default())
            .map_err(|e| e.to_string())?;
        Ok(json!({
            "url": url,
            "name": info.name,
            "sign_in": info.sign_in,
            "providers": info.providers,
            "read_only": info.read_only,
            "anonymous": info.anonymous,
        }))
    }

    /// The provider to use: the one given, or the server's only one.
    fn pick_provider(url: &str, provider: Option<&str>) -> Result<String, String> {
        if let Some(p) = provider {
            return Ok(p.to_owned());
        }
        let info = patina_remote::server_info(url, &patina_remote::ConnectOptions::default())
            .map_err(|e| e.to_string())?;
        match info.providers.as_slice() {
            [one] => Ok(one.id.clone()),
            [] => Err(format!(
                "{url} offers no single sign-on; sign in with a password"
            )),
            many => Err(format!(
                "{url} offers several providers; choose one of {}",
                many.iter()
                    .map(|p| p.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// Single sign-on through the system browser. Returns at once; the
    /// server's entry shows the wait and connects when the browser comes
    /// back. The browser build goes to the provider's page instead.
    pub fn sign_in_sso(
        &mut self,
        url: &str,
        provider: Option<&str>,
        ctx: &egui::Context,
    ) -> Result<Value, String> {
        let url = normalise(url)?;
        let provider = Self::pick_provider(&url, provider)?;
        #[cfg(target_arch = "wasm32")]
        {
            let _ = ctx;
            let to = format!("{url}/api/v1/auth/oidc/{provider}/authorize?client=web");
            web_sys::window()
                .ok_or("no window")?
                .location()
                .assign(&to)
                .map_err(|e| format!("{e:?}"))?;
            Ok(json!({ "url": url, "provider": provider, "waiting": "browser" }))
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let flow = patina_remote::sso::BrowserSignIn::start(
                &url,
                &provider,
                &ConnectOptions::default(),
            )
            .map_err(|e| e.to_string())?;
            let open = flow.url.clone();
            if std::env::var_os("PATINA_NO_BROWSER").is_none()
                && let Err(e) = webbrowser::open(&open)
            {
                log::warn!("could not open the browser: {e}");
            }
            let i = self.entry_index(&url, "");
            let e = &mut self.entries[i];
            e.error = None;
            e.waiting = Some(Waiting::Browser { url: open.clone() });
            e.connecting = Some(Job::spawn(ctx, move || {
                flow.finish(std::time::Duration::from_secs(300))
                    .map_err(|e| e.to_string())
            }));
            Ok(json!({
                "url": url,
                "provider": provider,
                "waiting": "browser",
                "sign_in_url": open,
            }))
        }
    }

    /// Single sign-on with a device code, for when there is no browser
    /// here (`--headless`, an agent, a remote session). Returns the code
    /// and the address to type it at; the entry connects once approved.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn sign_in_device(&mut self, url: &str, ctx: &egui::Context) -> Result<Value, String> {
        let url = normalise(url)?;
        let dev = patina_remote::sso::DeviceSignIn::start(&url, "", &ConnectOptions::default())
            .map_err(|e| e.to_string())?;
        let reply = json!({
            "url": url,
            "user_code": dev.user_code,
            "verification_uri": dev.verification_uri,
            "verification_uri_complete": dev.verification_uri_complete,
            "expires_in": dev.expires_in,
        });
        let i = self.entry_index(&url, "");
        let e = &mut self.entries[i];
        e.error = None;
        e.waiting = Some(Waiting::Device {
            code: dev.user_code.clone(),
            uri: dev.verification_uri.clone(),
            complete: dev.verification_uri_complete.clone(),
        });
        e.connecting = Some(Job::spawn(ctx, move || {
            dev.wait().map_err(|e| e.to_string())
        }));
        Ok(reply)
    }

    /// Sign out: revoke the token and forget the server (the local server
    /// stays listed, disconnected).
    pub fn sign_out(&mut self, key: &str) -> Result<(), String> {
        #[cfg(not(target_arch = "wasm32"))]
        let keychain = self.keychain;
        let e = self
            .find_mut(key)
            .ok_or_else(|| format!("no server {key}"))?;
        if let Some(s) = e.store.take()
            && !e.local
        {
            let _ = s.logout();
        }
        e.projects.clear();
        e.work = None;
        e.home = None;
        e.waiting = None;
        e.terms = None;
        e.connecting = None;
        let url = e.url.clone();
        #[cfg(not(target_arch = "wasm32"))]
        if keychain && !e.local {
            crate::keychain::delete(&e.url, &e.login);
        }
        // The browser's own server stays listed, ready to sign in again.
        if !e.local && !cfg!(target_arch = "wasm32") {
            self.entries.retain(|e| e.url != url);
        }
        self.save();
        #[cfg(target_arch = "wasm32")]
        go_to_front();
        Ok(())
    }

    /// Accept the server's terms of use, as shown, and carry on.
    pub fn accept_terms(&mut self, key: &str) -> Result<(), String> {
        let e = self
            .find_mut(key)
            .ok_or_else(|| format!("no server {key}"))?;
        let (Some(s), Some(t)) = (e.store.clone(), e.terms.as_ref()) else {
            return Err(format!("{} has no terms waiting to be accepted", e.label()));
        };
        if let Err(err) = s.accept_terms(&t.version) {
            // Changed since they were shown: show the new ones.
            e.load_terms(&s);
            return Err(err.to_string());
        }
        e.terms = None;
        e.refresh_projects();
        Ok(())
    }

    /// My work on one server, read again: only that, for review mode, which
    /// asks after every case.
    pub fn refresh_work(&mut self, key: &str) -> Result<patina_core::work::MyWork, String> {
        let e = self
            .find_mut(key)
            .ok_or_else(|| format!("no server {key}"))?;
        let read = match (&e.store, &e.terms) {
            (Some(s), None) => s.my_work().ok(),
            _ => None,
        };
        match read {
            Some(w) => {
                e.work = Some(w.clone());
                Ok(w)
            }
            // What went wrong (new terms, signed out) is the full
            // reload's to say.
            None => {
                let e = self.refresh(key)?;
                e.work
                    .clone()
                    .ok_or_else(|| format!("{} gave no My work", e.label()))
            }
        }
    }

    /// Re-read a server's project list.
    pub fn refresh(&mut self, key: &str) -> Result<&ServerEntry, String> {
        let e = self
            .find_mut(key)
            .ok_or_else(|| format!("no server {key}"))?;
        e.refresh_projects();
        if let Some(t) = &e.terms {
            return Err(format!(
                "{} asks you to accept its {} first (server.list shows them; server.accept-terms accepts)",
                e.label(),
                t.title.to_lowercase()
            ));
        }
        if let Some(err) = &e.error {
            return Err(err.clone());
        }
        Ok(e)
    }

    pub fn to_json(&self) -> Value {
        Value::Array(self.entries.iter().map(ServerEntry::to_json).collect())
    }

    fn save(&self) {
        let Some(dir) = &self.dir else { return };
        let saved: Vec<Saved> = self
            .entries
            .iter()
            .filter(|e| !e.local)
            .filter_map(|e| {
                let store = e.store.as_ref()?;
                if store.is_anonymous() {
                    return Some(Saved {
                        url: e.url.clone(),
                        login: String::new(),
                        name: e.name.clone(),
                        token: String::new(),
                        anonymous: true,
                    });
                }
                let token = store.token().to_owned();
                #[cfg(not(target_arch = "wasm32"))]
                let kept = self.keychain && crate::keychain::save(&e.url, &e.login, &token);
                #[cfg(target_arch = "wasm32")]
                let kept = false;
                Some(Saved {
                    url: e.url.clone(),
                    login: e.login.clone(),
                    name: e.name.clone(),
                    token: if kept { String::new() } else { token },
                    anonymous: false,
                })
            })
            .collect();
        let _ = std::fs::create_dir_all(dir);
        let text = serde_json::to_string_pretty(&saved).unwrap_or_default();
        if let Err(e) = patina_core::files::write_private(&dir.join("servers.json"), &text) {
            log::warn!("could not save servers: {e}");
        }
    }
}

/// What the page says when a sign-in link no longer works.
#[cfg(target_arch = "wasm32")]
pub const SPENT_LINK: &str = "That sign-in link has expired or was already used. \
     Links work once, for 10 minutes. If the server runs with `patina serve`, run it \
     again on that computer for a new link.";

/// Take the one-time code from a `#sign-in=CODE` link, and remove it from
/// the address bar so it is not bookmarked or shared.
#[cfg(target_arch = "wasm32")]
fn take_sign_in_code() -> Option<String> {
    let w = web_sys::window()?;
    let hash = w.location().hash().ok()?;
    let code = hash.strip_prefix("#sign-in=")?.to_owned();
    let path = w.location().pathname().unwrap_or_else(|_| "/app/".into());
    if let Ok(h) = w.history() {
        let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&path));
    }
    (!code.is_empty()).then_some(code)
}

/// Send the page to the server's sign-in page (`/sign-in`), which returns
/// to this address, slide and view included, once signed in.
#[cfg(target_arch = "wasm32")]
fn go_to_sign_in() {
    let Some(w) = web_sys::window() else { return };
    let l = w.location();
    let here = format!(
        "{}{}{}",
        l.pathname().unwrap_or_default(),
        l.search().unwrap_or_default(),
        l.hash().unwrap_or_default()
    );
    let next: String = js_sys::encode_uri_component(&here).into();
    let _ = l.assign(&format!("/sign-in?next={next}"));
}

/// After signing out in the browser, go to the server's front page.
#[cfg(target_arch = "wasm32")]
fn go_to_front() {
    if let Some(w) = web_sys::window() {
        let _ = w.location().assign("/");
    }
}

/// `host:port` becomes `https://host:port`, or `http://` for this computer
/// (`localhost`, `127.x.x.x`, `[::1]`), where `patina serve` speaks plain
/// HTTP; a trailing slash goes.
pub fn normalise(url: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    if url.is_empty() {
        return Err("give the server's address".into());
    }
    Ok(if url.contains("://") {
        url.to_owned()
    } else if is_loopback(url) {
        format!("http://{url}")
    } else {
        format!("https://{url}")
    })
}

/// Whether an address without a scheme names this computer.
fn is_loopback(addr: &str) -> bool {
    let host_port = addr.split('/').next().unwrap_or(addr);
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or(rest)
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };
    let host = host.to_ascii_lowercase();
    host == "localhost"
        || host.ends_with(".localhost")
        || host == "::1"
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// A project of a server as JSON for commands and agents.
pub fn project_json(server: &ServerEntry, p: &ServerProject) -> Value {
    use patina_core::Action;
    let may: serde_json::Map<String, Value> = [
        ("view", Action::View),
        ("annotate", Action::Annotate),
        ("edit_others_annotations", Action::EditOthersAnnotations),
        ("organise", Action::Organise),
        ("manage", Action::Manage),
    ]
    .into_iter()
    .map(|(k, a)| (k.to_owned(), p.access.allows(a).into()))
    .collect();
    json!({
        "server": server.url,
        "id": p.info.id,
        "name": p.info.name,
        "description": p.info.description,
        "group": p.group.name,
        "level": p.group.level,
        "owner": p.owner,
        "may": may,
        "expires_at": p.expires_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_get_a_scheme() {
        assert_eq!(
            normalise("lab.example.org:7171/").unwrap(),
            "https://lab.example.org:7171"
        );
        assert_eq!(
            normalise("http://127.0.0.1:7272").unwrap(),
            "http://127.0.0.1:7272"
        );
        assert!(normalise("  ").is_err());
    }

    #[test]
    fn this_computer_defaults_to_plain_http() {
        for (given, want) in [
            ("127.0.0.1:7272", "http://127.0.0.1:7272"),
            ("localhost:7272/", "http://localhost:7272"),
            ("LocalHost", "http://LocalHost"),
            ("patina.localhost:7272", "http://patina.localhost:7272"),
            ("[::1]:7272", "http://[::1]:7272"),
            ("127.1.2.3", "http://127.1.2.3"),
            ("localhost.example.org", "https://localhost.example.org"),
            ("10.0.0.5:7272", "https://10.0.0.5:7272"),
            ("https://localhost:7272", "https://localhost:7272"),
        ] {
            assert_eq!(normalise(given).unwrap(), want, "{given}");
        }
    }
}
