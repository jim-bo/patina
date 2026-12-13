//! The servers the app knows: signed-in Patina servers, kept between runs,
//! and the one `patina serve` runs on this computer.
//!
//! Each saved server is a URL, a login and a sign-in token in
//! `servers.json` in Patina's settings folder, readable only by the user.
//! Connections are made on worker threads, so an unreachable server never
//! holds up the window.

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
    token: String,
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
    connecting: Option<Job<Result<ServerStore, String>>>,
}

impl ServerEntry {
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
            "connecting": self.connecting(),
            "error": self.error,
            "projects": self.projects.len(),
        })
    }

    fn refresh_projects(&mut self) {
        if let Some(s) = &self.store {
            match s.server_projects() {
                Ok(p) => {
                    self.projects = p;
                    self.error = None;
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
    }

    fn connected(&mut self, store: ServerStore) {
        self.name = patina_core::ProjectStore::display_name(&store).to_owned();
        self.login = store.login_name().to_owned();
        self.store = Some(Arc::new(store));
        self.error = None;
        self.refresh_projects();
    }
}

/// Every server the app knows.
#[derive(Default)]
pub struct Servers {
    pub entries: Vec<ServerEntry>,
    /// Settings folder; `None` keeps nothing between runs (tests).
    dir: Option<PathBuf>,
}

impl Servers {
    /// The saved servers, and `patina serve`'s if it has a token file;
    /// each connects in the background.
    pub fn load(dir: Option<&Path>, ctx: &egui::Context) -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = dir;
            Self::browser(ctx)
        }
        #[cfg(not(target_arch = "wasm32"))]
        Self::load_saved(dir, ctx)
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
                    patina_core::PatinaError::Unauthorized(_) => "Sign in to continue.".to_owned(),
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
        Self {
            entries: vec![ServerEntry {
                url,
                name: String::new(),
                login: String::new(),
                local: false,
                store: None,
                error: None,
                projects: Vec::new(),
                connecting: Some(connecting),
            }],
            dir: None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load_saved(dir: Option<&Path>, ctx: &egui::Context) -> Self {
        let mut s = Self {
            entries: Vec::new(),
            dir: dir.map(Path::to_path_buf),
        };
        let Some(dir) = dir else { return s };
        let saved: Vec<Saved> = std::fs::read_to_string(dir.join("servers.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let local_dir = dir.join("server");
        if local_dir.join("local-token").is_file() {
            let d = local_dir.clone();
            s.entries.push(ServerEntry {
                url: LOCAL_URL.into(),
                name: "This computer's server".into(),
                login: String::new(),
                local: true,
                store: None,
                error: None,
                projects: Vec::new(),
                connecting: Some(Job::spawn(ctx, move || {
                    ServerStore::local(LOCAL_URL, &d).map_err(|e| e.to_string())
                })),
            });
        }
        for sv in saved {
            if s.entries.iter().any(|e| e.url == sv.url) {
                continue;
            }
            let (url, token) = (sv.url.clone(), sv.token.clone());
            s.entries.push(ServerEntry {
                url: sv.url,
                name: sv.name,
                login: sv.login,
                local: false,
                store: None,
                error: None,
                projects: Vec::new(),
                connecting: Some(Job::spawn(ctx, move || {
                    ServerStore::with_token(&url, &token, &ConnectOptions::default())
                        .map_err(|e| e.to_string())
                })),
            });
        }
        s
    }

    /// Collect finished connections. Returns true if anything changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        for e in &mut self.entries {
            if let Some(r) = e.connecting.as_mut().and_then(Job::take) {
                e.connecting = None;
                changed = true;
                match r {
                    Ok(store) => e.connected(store),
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

    fn find_mut(&mut self, key: &str) -> Option<&mut ServerEntry> {
        let key = key.trim_end_matches('/');
        self.entries
            .iter_mut()
            .find(|e| e.url == key || e.label().eq_ignore_ascii_case(key))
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
        let i = match self.entries.iter().position(|e| e.url == url) {
            Some(i) => i,
            None => {
                self.entries.push(ServerEntry {
                    url: url.clone(),
                    name: String::new(),
                    login: login.to_owned(),
                    local: false,
                    store: None,
                    error: None,
                    projects: Vec::new(),
                    connecting: None,
                });
                self.entries.len() - 1
            }
        };
        self.entries[i].connecting = None;
        self.entries[i].connected(store);
        self.save();
        Ok(&self.entries[i])
    }

    /// Sign out: revoke the token and forget the server (the local server
    /// stays listed, disconnected).
    pub fn sign_out(&mut self, key: &str) -> Result<(), String> {
        let e = self
            .find_mut(key)
            .ok_or_else(|| format!("no server {key}"))?;
        if let Some(s) = e.store.take()
            && !e.local
        {
            let _ = s.logout();
        }
        e.projects.clear();
        let url = e.url.clone();
        // The browser's own server stays listed, ready to sign in again.
        if !e.local && !cfg!(target_arch = "wasm32") {
            self.entries.retain(|e| e.url != url);
        }
        self.save();
        Ok(())
    }

    /// Re-read a server's project list.
    pub fn refresh(&mut self, key: &str) -> Result<&ServerEntry, String> {
        let e = self
            .find_mut(key)
            .ok_or_else(|| format!("no server {key}"))?;
        e.refresh_projects();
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
                Some(Saved {
                    url: e.url.clone(),
                    login: e.login.clone(),
                    name: e.name.clone(),
                    token: e.store.as_ref()?.token().to_owned(),
                })
            })
            .collect();
        let _ = std::fs::create_dir_all(dir);
        let text = serde_json::to_string_pretty(&saved).unwrap_or_default();
        if let Err(e) = write_private(&dir.join("servers.json"), &text) {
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
    if let Ok(h) = w.history() {
        let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some("/"));
    }
    (!code.is_empty()).then_some(code)
}

/// `host:port` becomes `https://host:port`; a trailing slash goes.
pub fn normalise(url: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    if url.is_empty() {
        return Err("give the server's address".into());
    }
    Ok(if url.contains("://") {
        url.to_owned()
    } else {
        format!("https://{url}")
    })
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(text.as_bytes())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, text)
    }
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
}
