//! The server's own web pages: the landing page at `/`, the sign-in form at
//! `/sign-in`, sign-out, and the theme files under `/theme/`.
//!
//! They are plain HTML rendered from Jinja-style templates (minijinja), so
//! a deployer can brand them without writing Rust, in three steps that each
//! go further than the last:
//!
//! 1. `[site]` in `server.toml`: name, tagline, accent colour, notice,
//!    links, the order of the sign-in methods.
//! 2. A theme folder (`[site] theme_dir`): `logo.svg`, `favicon.svg`,
//!    `custom.css` (loaded after the built-in stylesheet), `landing.md`
//!    (the landing page's text) and any images the pages use.
//! 3. `templates/` in the theme folder: a copy of any built-in template
//!    (`base.html`, `landing.html`, `sign-in.html`, `sign-in-card.html`,
//!    `message.html`) replaces it. `patina-server theme init DIR` writes
//!    them all out to start from.
//!
//! The built-in templates and files are compiled in, so a server without a
//! theme folder looks finished. Templates are read at start and again on
//! `SIGHUP`; with `--theme-dev` on every request.
//!
//! The pages send a strict Content-Security-Policy: scripts, styles and
//! images come from this server only, and nothing may frame them. The
//! sign-in form is a real `<form>` so password managers fill it; as a form
//! post cannot carry the API's `x-patina-csrf` header, it carries a token
//! that must match a cookie (and the `Origin`, when sent, must be this
//! server).

use std::borrow::Cow;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use minijinja::Environment;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::auth;
use crate::db::User;
use crate::server::{PLAIN_COOKIE, SECURE_COOKIE, Server};
use crate::sso::Peer;
use crate::sync::Shared;

/// The policy sent with every page here: nothing from elsewhere, no inline
/// script or style, no framing.
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
     img-src 'self' data:; font-src 'self'; form-action 'self'; frame-ancestors 'none'; \
     base-uri 'none'";

/// The form token's cookie over HTTPS (`__Host-`: this host only, path `/`).
const SECURE_FORM_COOKIE: &str = "__Host-patina_form";
/// The form token's cookie over plain HTTP.
const PLAIN_FORM_COOKIE: &str = "patina_form";

/// The built-in templates. A file of the same name in the theme folder's
/// `templates/` replaces one.
pub const TEMPLATES: &[(&str, &str)] = &[
    ("base.html", include_str!("../site/templates/base.html")),
    ("home.html", include_str!("../site/templates/home.html")),
    (
        "app-frame.html",
        include_str!("../site/templates/app-frame.html"),
    ),
    (
        "landing.html",
        include_str!("../site/templates/landing.html"),
    ),
    (
        "sign-in.html",
        include_str!("../site/templates/sign-in.html"),
    ),
    (
        "sign-in-card.html",
        include_str!("../site/templates/sign-in-card.html"),
    ),
    (
        "message.html",
        include_str!("../site/templates/message.html"),
    ),
    ("terms.html", include_str!("../site/templates/terms.html")),
];

/// A sample `terms.md` for `theme init`: a template to replace with the
/// institution's own terms.
pub const TERMS: &str = include_str!("../site/terms.md");

/// The built-in theme files, served at `/theme/NAME`. A file of the same
/// name in the theme folder replaces one.
pub const FILES: &[(&str, &[u8])] = &[
    ("patina.css", include_bytes!("../site/patina.css")),
    ("app-frame.css", include_bytes!("../site/app-frame.css")),
    ("site.js", include_bytes!("../site/site.js")),
    ("logo.svg", include_bytes!("../site/logo.svg")),
    ("favicon.svg", include_bytes!("../site/favicon.svg")),
];

/// The landing page's text when the theme folder has no `landing.md`.
pub const LANDING: &str = include_str!("../site/landing.md");

/// `[site]` in `server.toml`: how the server's own pages look.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SiteConfig {
    /// Shown in the header and the page titles (default `Patina`).
    pub name: Option<String>,
    /// The landing page's heading (default: the name).
    pub tagline: Option<String>,
    /// Logo, favicon, `custom.css`, `landing.md`, images and `templates/`.
    pub theme_dir: Option<PathBuf>,
    /// The main colour: buttons, links, focus rings. `#rgb`, `#rrggbb` or
    /// `#rrggbbaa`.
    pub accent: Option<String>,
    /// Show the landing page at `/`. `false`: `/` goes to `/sign-in`.
    pub landing: bool,
    /// A line shown on every page, such as "Research use only".
    pub notice: Option<String>,
    /// A line in the footer, such as the department's name.
    pub footer: Option<String>,
    /// Where the "Documentation" link goes. Unset: the server's own copy at
    /// `/docs/` when it has one (`--docs`), else no link. `""`: no link.
    pub docs: Option<String>,
    /// File names in the theme folder (or built in).
    pub logo: String,
    pub favicon: String,
    /// An image under the landing page's text.
    pub hero: Option<String>,
    /// The pages' `lang`.
    pub lang: String,
    /// Let `landing.md` contain raw HTML. Off: HTML in it is shown as text.
    pub allow_html: bool,
    /// Links in the header (`[[site.links]]`).
    pub links: Vec<SiteLink>,
    pub sign_in: SignInSite,
    pub home: HomeSite,
    pub terms: TermsSite,
}

/// `[site.terms]`: terms of use that everyone accepts before using the
/// server, on the web and in the desktop app.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TermsSite {
    /// Turns the terms on. Change it whenever the terms change, and
    /// everyone is asked to accept them again.
    pub version: Option<String>,
    /// The terms' heading.
    pub title: String,
    /// A line above the terms, for someone who has not accepted them yet.
    pub intro: Option<String>,
    /// The terms, as Markdown in the theme folder. `{{ site.name }}` and
    /// `{{ terms.version }}` are filled in.
    pub file: String,
}

impl Default for TermsSite {
    fn default() -> Self {
        Self {
            version: None,
            title: "Terms of use".into(),
            intro: None,
            file: "terms.md".into(),
        }
    }
}

/// The terms of use, as loaded.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Terms {
    pub version: String,
    pub title: String,
    /// The text after filling in its values, as Markdown.
    pub markdown: String,
    /// The same as HTML.
    pub html: String,
}

/// `[site.home]`: the page people land on once signed in.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HomeSite {
    /// Which sections to show, in order: `continue`, `work`, `projects`,
    /// `recent`, `help`. An administrator also gets `admin` at the end.
    pub sections: Vec<String>,
}

/// Every section `[site.home] sections` may name.
pub const HOME_SECTIONS: [&str; 5] = ["continue", "work", "projects", "recent", "help"];

impl Default for HomeSite {
    fn default() -> Self {
        Self {
            sections: HOME_SECTIONS.iter().map(|s| (*s).to_owned()).collect(),
        }
    }
}

impl Default for SiteConfig {
    fn default() -> Self {
        Self {
            name: None,
            tagline: None,
            theme_dir: None,
            accent: None,
            landing: true,
            notice: None,
            footer: None,
            docs: None,
            logo: "logo.svg".into(),
            favicon: "favicon.svg".into(),
            hero: None,
            lang: "en".into(),
            allow_html: false,
            links: Vec::new(),
            sign_in: SignInSite::default(),
            home: HomeSite::default(),
            terms: TermsSite::default(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SiteLink {
    pub label: String,
    pub url: String,
}

/// `[site.sign_in]`: the sign-in box.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SignInSite {
    /// Provider ids and `password`, in the order to show them; the first is
    /// the big button. Default: the providers in `[[auth.oidc]]` order, then
    /// the password form. Methods left out are not shown.
    pub order: Vec<String>,
    /// With one provider and passwords off, skip the page and go straight
    /// to the provider. `/sign-in?password` still shows it (for admins).
    pub auto_redirect: bool,
    /// The box's heading.
    pub title: String,
    /// A line under the heading.
    pub intro: Option<String>,
}

impl Default for SignInSite {
    fn default() -> Self {
        Self {
            order: Vec::new(),
            auto_redirect: false,
            title: "Sign in".into(),
            intro: None,
        }
    }
}

/// The templates and the landing text, as loaded.
struct Loaded {
    env: Environment<'static>,
    landing: String,
    terms: Option<Arc<Terms>>,
}

/// The server's pages: settings and loaded templates.
pub struct Site {
    pub cfg: SiteConfig,
    dev: bool,
    /// The server serves the documentation at `/docs/`.
    local_docs: bool,
    loaded: RwLock<Arc<Loaded>>,
}

impl Site {
    /// Check the settings and load the templates. Fails on a bad setting or
    /// a template that does not parse, so a mistake shows at start.
    pub fn new(cfg: SiteConfig, dev: bool) -> Result<Self, String> {
        check_config(&cfg)?;
        let loaded = load(&cfg)?;
        Ok(Self {
            cfg,
            dev,
            local_docs: false,
            loaded: RwLock::new(Arc::new(loaded)),
        })
    }

    /// The server serves the documentation at `/docs/` (`--docs`).
    pub fn with_local_docs(mut self, yes: bool) -> Self {
        self.local_docs = yes;
        self
    }

    /// Read the theme folder's templates and `landing.md` again (`SIGHUP`).
    /// On an error the pages keep the templates they had.
    pub fn reload(&self) -> Result<(), String> {
        let l = load(&self.cfg)?;
        *self.loaded.writing() = Arc::new(l);
        Ok(())
    }

    fn loaded(&self) -> Result<Arc<Loaded>, String> {
        if self.dev {
            return load(&self.cfg).map(Arc::new);
        }
        Ok(self.loaded.reading().clone())
    }

    /// Where the header's Documentation link goes: `[site] docs`, else the
    /// server's own copy at `/docs/` when it has one. `docs = ""` hides it.
    pub(crate) fn docs_link(&self) -> Option<String> {
        match &self.cfg.docs {
            Some(d) if d.is_empty() => None,
            Some(d) => Some(d.clone()),
            None => self.local_docs.then(|| "/docs/".to_owned()),
        }
    }

    /// The name in the header and titles.
    pub fn name(&self) -> &str {
        self.cfg.name.as_deref().unwrap_or("Patina")
    }

    /// The terms of use everyone must accept, when `[site.terms]` sets a
    /// version.
    pub fn terms(&self) -> Option<Arc<Terms>> {
        match self.loaded() {
            Ok(l) => l.terms.clone(),
            // A theme folder broken under --theme-dev: keep asking for the
            // version that is set, with the text that could be read.
            Err(_) => self.loaded.reading().terms.clone(),
        }
    }

    /// Render a template with `ctx` added to the site's own values.
    pub fn render(&self, name: &str, ctx: Value) -> Result<String, String> {
        let l = self.loaded()?;
        let mut all = self.base_context();
        if let (Value::Object(a), Value::Object(c)) = (&mut all, ctx) {
            a.extend(c);
        }
        let tmpl = l
            .env
            .get_template(name)
            .map_err(|e| format!("template {name}: {e:#}"))?;
        // The landing text and a message's body are HTML already: mark them
        // safe so they are not escaped a second time.
        let body = all
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let v = minijinja::context! {
            landing => minijinja::Value::from_safe_string(l.landing.clone()),
            body => minijinja::Value::from_safe_string(body),
            ..minijinja::Value::from(minijinja::value::Serde(&all))
        };
        tmpl.render(v)
            .map_err(|e| format!("template {name}: {e:#}"))
    }

    /// The values every page gets under `site`.
    fn base_context(&self) -> Value {
        let c = &self.cfg;
        let custom_css = self.has_custom_css();
        json!({
            "site": {
                "name": self.name(),
                "tagline": c.tagline,
                "notice": c.notice,
                "footer": c.footer,
                "docs": self.docs_link(),
                "links": c.links,
                "logo": c.logo,
                "favicon": c.favicon,
                "hero": c.hero,
                "lang": c.lang,
                "custom_css": custom_css,
                "version": env!("CARGO_PKG_VERSION"),
                "terms": self.terms().map(|t| json!({ "version": t.version, "title": t.title })),
            },
            "user": null,
            "csrf": "",
        })
    }

    /// Does the theme folder have a `custom.css`?
    pub fn has_custom_css(&self) -> bool {
        self.cfg
            .theme_dir
            .as_ref()
            .is_some_and(|d| d.join("custom.css").is_file())
    }

    /// A theme file: the theme folder's, else a built-in one. `vars.css`
    /// is made from the settings.
    pub fn file(&self, path: &str) -> Option<(Cow<'static, [u8]>, &'static str)> {
        let rel = safe_relative(path)?;
        if rel.starts_with("templates") {
            return None;
        }
        let kind = content_type(path)?;
        if path == "vars.css" {
            let mut css = String::from(":root {");
            if let Some(a) = &self.cfg.accent {
                css += &format!(" --accent: {a};");
            }
            css += " }\n";
            return Some((Cow::Owned(css.into_bytes()), kind));
        }
        if let Some(d) = &self.cfg.theme_dir {
            let p = d.join(&rel);
            if p.is_file()
                && let Ok(bytes) = std::fs::read(&p)
            {
                return Some((Cow::Owned(bytes), kind));
            }
        }
        FILES
            .iter()
            .find(|(n, _)| *n == path)
            .map(|(_, b)| (Cow::Borrowed(*b), kind))
    }

    /// Render every template with sample values: `patina-server theme
    /// check`. Returns what went wrong.
    pub fn check(&self) -> Vec<String> {
        let user = json!({ "login": "alice", "name": "Alice Example" });
        let methods = json!([
            { "kind": "provider", "id": "hospital", "label": "Sign in with Hospital account",
              "url": "/api/v1/auth/oidc/hospital/authorize" },
            { "kind": "password" },
        ]);
        let sign_in = json!({ "title": self.cfg.sign_in.title, "intro": self.cfg.sign_in.intro,
            "methods": methods, "none": "" });
        let cases = [
            (
                "landing.html",
                json!({ "sign_in": sign_in, "next": "/", "login": "", "error": null }),
            ),
            ("landing.html", json!({ "user": user, "app": "/app/" })),
            (
                "sign-in.html",
                json!({ "sign_in": sign_in, "next": "/", "login": "alice",
                "error": "Wrong user name or password." }),
            ),
            (
                "message.html",
                json!({ "title": "Signed out", "body": "<p>Bye.</p>" }),
            ),
            ("app-frame.html", json!({ "user": user, "csrf": "x" })),
            (
                "home.html",
                json!({ "user": user, "csrf": "x", "app": "/app/",
                    "sections": ["continue", "work", "projects", "recent", "help", "admin"],
                    "home": sample_home() }),
            ),
            (
                "message.html",
                json!({ "user": user, "title": "Signed in", "body": "<p>Hi.</p>" }),
            ),
            (
                "terms.html",
                json!({ "user": user, "csrf": "x", "next": "/home", "accepted": null,
                    "terms": { "version": "1", "title": "Terms of use", "intro": "Please read." },
                    "body": "<p>Be good.</p>" }),
            ),
            (
                "terms.html",
                json!({ "user": user, "accepted": "2026-12-16T09:00:00Z",
                    "terms": { "version": "1", "title": "Terms of use" }, "body": "<p>Be good.</p>" }),
            ),
        ];
        let mut problems = Vec::new();
        for (name, ctx) in cases {
            if let Err(e) = self.render(name, ctx) {
                problems.push(e);
            }
        }
        for f in [&self.cfg.logo, &self.cfg.favicon]
            .into_iter()
            .chain(self.cfg.hero.as_ref())
        {
            if self.file(f).is_none() {
                problems.push(format!(
                    "{f}: not in the theme folder, and not a built-in file"
                ));
            }
        }
        problems
    }
}

fn check_config(c: &SiteConfig) -> Result<(), String> {
    for s in &c.home.sections {
        if !HOME_SECTIONS.contains(&s.as_str()) {
            return Err(format!(
                "[site.home] sections: {s:?} is not one of {}",
                HOME_SECTIONS.join(", ")
            ));
        }
    }
    if let Some(a) = &c.accent {
        let hex = a.strip_prefix('#').unwrap_or("");
        if !matches!(hex.len(), 3 | 4 | 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!(
                "[site] accent = {a:?}: give a colour as #rgb or #rrggbb"
            ));
        }
    }
    if let Some(d) = &c.theme_dir
        && !d.is_dir()
    {
        return Err(format!(
            "[site] theme_dir = {}: no such folder",
            d.display()
        ));
    }
    for f in [&c.logo, &c.favicon].into_iter().chain(c.hero.as_ref()) {
        if safe_relative(f).is_none() || content_type(f).is_none() {
            return Err(format!(
                "[site]: {f:?} must be a file name in the theme folder (png, jpg, svg, webp, gif or ico)"
            ));
        }
    }
    if let Some(v) = &c.terms.version {
        if v.trim().is_empty() || v.len() > 100 {
            return Err("[site.terms] version: give a short label, such as \"2026-12\"".into());
        }
        if safe_relative(&c.terms.file).is_none() || !c.terms.file.ends_with(".md") {
            return Err(format!(
                "[site.terms] file = {:?}: give a .md file name in the theme folder",
                c.terms.file
            ));
        }
        match &c.theme_dir {
            Some(d) if d.join(&c.terms.file).is_file() => {}
            _ => {
                return Err(format!(
                    "[site.terms] needs the terms in the theme folder as {} \
                     (`patina-server theme init` writes a sample to edit)",
                    c.terms.file
                ));
            }
        }
    }
    let ok_url = |u: &str| {
        u.starts_with("https://")
            || u.starts_with("http://")
            || (u.starts_with('/') && !u.starts_with("//"))
    };
    for l in &c.links {
        if !ok_url(&l.url) {
            return Err(format!(
                "[[site.links]] {:?}: the url must start with https://, http:// or /",
                l.label
            ));
        }
    }
    if let Some(d) = &c.docs
        && !d.is_empty()
        && !ok_url(d)
    {
        return Err(format!(
            "[site] docs = {d:?}: give a URL starting with https://, http:// or /"
        ));
    }
    Ok(())
}

fn load(cfg: &SiteConfig) -> Result<Loaded, String> {
    let mut env = Environment::new();
    let dir = cfg.theme_dir.clone();
    env.set_loader(move |name| {
        if let (Some(d), Some(rel)) = (&dir, safe_relative(name)) {
            let p = d.join("templates").join(rel);
            if p.is_file() {
                return std::fs::read_to_string(&p).map(Some).map_err(|e| {
                    minijinja::Error::new(
                        minijinja::ErrorKind::InvalidOperation,
                        format!("{}: {e}", p.display()),
                    )
                });
            }
        }
        Ok(TEMPLATES
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, t)| (*t).to_owned()))
    });
    // Parse every template now, so a mistake shows at start.
    for (name, _) in TEMPLATES {
        env.get_template(name)
            .map_err(|e| format!("template {name}: {e:#}"))?;
    }
    let text = match &cfg.theme_dir {
        Some(d) if d.join("landing.md").is_file() => std::fs::read_to_string(d.join("landing.md"))
            .map_err(|e| format!("{}: {e}", d.join("landing.md").display()))?,
        _ => LANDING.to_owned(),
    };
    let terms = match &cfg.terms.version {
        Some(version) => Some(Arc::new(load_terms(cfg, &env, version)?)),
        None => None,
    };
    Ok(Loaded {
        env,
        landing: markdown(&text, cfg.allow_html),
        terms,
    })
}

/// Read the terms file and fill in its values.
fn load_terms(
    cfg: &SiteConfig,
    env: &Environment<'static>,
    version: &str,
) -> Result<Terms, String> {
    let path = cfg
        .theme_dir
        .as_ref()
        .map(|d| d.join(&cfg.terms.file))
        .ok_or("[site.terms] needs [site] theme_dir")?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let ctx = minijinja::context! {
        site => minijinja::context! { name => cfg.name.as_deref().unwrap_or("Patina") },
        terms => minijinja::context! { version => version, title => &cfg.terms.title },
    };
    let filled = env
        .render_str(&text, ctx)
        .map_err(|e| format!("{}: {e:#}", path.display()))?;
    Ok(Terms {
        version: version.to_owned(),
        title: cfg.terms.title.clone(),
        html: markdown(&filled, cfg.allow_html),
        markdown: filled,
    })
}

/// Markdown to HTML. Without `allow_html`, HTML in the text is shown as
/// text.
pub fn markdown(text: &str, allow_html: bool) -> String {
    use pulldown_cmark::{Event, Options, Parser};
    let parser =
        Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH).map(|e| {
            match e {
                Event::Html(h) | Event::InlineHtml(h) if !allow_html => Event::Text(h),
                e => e,
            }
        });
    let mut out = String::new();
    pulldown_cmark::html::push_html(&mut out, parser);
    out
}

/// `path` as a relative path with no `..`, or `None`.
fn safe_relative(path: &str) -> Option<PathBuf> {
    if path.is_empty() || path.contains('\\') || path.contains('\0') {
        return None;
    }
    let p = Path::new(path);
    p.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then(|| p.to_path_buf())
}

fn content_type(path: &str) -> Option<&'static str> {
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        _ => return None,
    })
}

// ---- requests ----

type St = State<Arc<Server>>;

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .find_map(|c| {
            let (k, v) = c.trim().split_once('=')?;
            (k == name && !v.is_empty()).then_some(v)
        })
}

/// The browser's session cookie, if it has one.
fn session_token(headers: &HeaderMap) -> Option<&str> {
    cookie(headers, SECURE_COOKIE).or_else(|| cookie(headers, PLAIN_COOKIE))
}

/// Who the session cookie signs in, if anyone.
pub(crate) async fn session_user(st: &Server, headers: &HeaderMap) -> Option<User> {
    let t = session_token(headers)?;
    st.db
        .user_for_token(&auth::token_hash(t))
        .await
        .ok()
        .flatten()
}

/// Where to go after signing in: a path on this server, never another site.
pub(crate) fn safe_next(next: Option<&str>) -> String {
    match next {
        Some(n)
            if n.starts_with('/')
                && !n.starts_with("//")
                && n.len() < 2048
                && !n.chars().any(|c| c.is_control() || c == '\\') =>
        {
            n.to_owned()
        }
        _ => "/".to_owned(),
    }
}

fn form_cookie_name(st: &Server) -> &'static str {
    if st.config().sessions.secure {
        SECURE_FORM_COOKIE
    } else {
        PLAIN_FORM_COOKIE
    }
}

/// The form token for this browser: the one its cookie holds, or a new
/// one with the `Set-Cookie` that stores it.
fn form_token(st: &Server, headers: &HeaderMap) -> Result<(String, Option<String>), String> {
    let name = form_cookie_name(st);
    if let Some(t) = cookie(headers, name)
        && t.len() >= 32
    {
        return Ok((t.to_owned(), None));
    }
    let t = auth::new_token().map_err(|e| e.to_string())?;
    let secure = if st.config().sessions.secure {
        "; Secure"
    } else {
        ""
    };
    let set = format!("{name}={t}; Path=/; HttpOnly; SameSite=Strict; Max-Age=86400{secure}");
    Ok((t, Some(set)))
}

/// Is this form post from one of this server's own pages? Its token must
/// match the cookie, and its `Origin`, when the browser sends one, must be
/// this server.
fn form_ok(st: &Server, headers: &HeaderMap, token: &str) -> bool {
    let Some(want) = cookie(headers, form_cookie_name(st)) else {
        return false;
    };
    if want.len() != token.len()
        || want
            .bytes()
            .zip(token.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            != 0
    {
        return false;
    }
    match headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
        None => true,
        Some(origin) => {
            let host = origin.split_once("://").map(|(_, h)| h).unwrap_or("");
            let own = headers
                .get(header::HOST)
                .and_then(|h| h.to_str().ok())
                .unwrap_or("");
            let public = st
                .config()
                .public_url
                .as_deref()
                .and_then(|u| u.split_once("://"))
                .map(|(_, h)| h.trim_end_matches('/'));
            !host.is_empty() && (host == own || Some(host) == public)
        }
    }
}

/// An HTML page with the site's headers.
fn html(status: StatusCode, body: String, cookies: &[String]) -> Response {
    let mut r = (status, body).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    for c in cookies {
        if let Ok(v) = c.parse() {
            h.append(header::SET_COOKIE, v);
        }
    }
    r
}

fn redirect(to: &str, cookies: &[String]) -> Response {
    let mut r = (
        StatusCode::SEE_OTHER,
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

/// Render `name`, or a plain error a deployer can act on.
fn page(st: &Server, status: StatusCode, name: &str, ctx: Value, cookies: &[String]) -> Response {
    match st.site.render(name, ctx) {
        Ok(body) => html(status, body, cookies),
        Err(e) => {
            log::error!("{e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("The page could not be drawn: {e}"),
            )
                .into_response()
        }
    }
}

/// A short page: a title and a few lines of HTML (escaped by the caller).
pub(crate) fn message(st: &Server, status: StatusCode, title: &str, body_html: &str) -> Response {
    page(
        st,
        status,
        "message.html",
        json!({ "title": title, "body": body_html }),
        &[],
    )
}

fn user_json(u: &User) -> Value {
    json!({ "login": u.login, "name": u.display_name })
}

/// Where the viewer is, when the server has the browser build.
fn app_path(st: &Server) -> Option<&'static str> {
    st.config().web_dir.as_ref().map(|_| "/app/")
}

/// The sign-in methods to show, in order.
fn methods(st: &Server, next: &str, show_password: bool) -> Vec<Value> {
    let providers = st.sso.providers();
    let passwords = st.passwords_allowed() || show_password;
    let order: Vec<String> = if st.site.cfg.sign_in.order.is_empty() {
        providers
            .iter()
            .map(|p| p.id.clone())
            .chain(std::iter::once("password".to_owned()))
            .collect()
    } else {
        let mut o = st.site.cfg.sign_in.order.clone();
        // Passwords are always there for admins who ask for them.
        if show_password && !o.iter().any(|m| m == "password") {
            o.push("password".into());
        }
        o
    };
    let next_q: String =
        openidconnect::url::form_urlencoded::byte_serialize(next.as_bytes()).collect();
    order
        .iter()
        .filter_map(|m| {
            if m == "password" {
                return (passwords && st.config().single_user.is_none())
                    .then(|| json!({ "kind": "password" }));
            }
            let p = providers.iter().find(|p| &p.id == m)?;
            Some(json!({
                "kind": "provider",
                "id": p.id,
                "label": p.label,
                "url": format!("/api/v1/auth/oidc/{}/authorize?client=web&next={next_q}", p.id),
            }))
        })
        .collect()
}

fn sign_in_context(st: &Server, next: &str, show_password: bool) -> Value {
    let s = &st.site.cfg.sign_in;
    json!({
        "title": s.title,
        "intro": s.intro,
        "methods": methods(st, next, show_password),
        "guest": st.config().guests.enabled,
        "none": "This server has no way to sign in from a browser. Ask its administrator.",
    })
}

/// `patina serve`'s account has no password: it signs in with a link.
fn link_only(st: &Server) -> Response {
    message(
        st,
        StatusCode::OK,
        "Sign in with a link",
        "<p>This Patina runs on this computer for one person, and signs in with a link. \
         Run <code>patina serve</code> again in a terminal: it prints a new link that \
         works once, for ten minutes.</p>",
    )
}

/// `GET /`: the landing page, or straight on for someone signed in.
async fn landing(State(st): St, headers: HeaderMap) -> Response {
    let user = session_user(&st, &headers).await;
    if user.is_some() {
        return redirect("/home", &[]);
    }
    if user.is_none() && st.config().single_user.is_some() {
        return link_only(&st);
    }
    if user.is_none() && !st.site.cfg.landing {
        return redirect("/sign-in", &[]);
    }
    let (csrf, set) = match form_token(&st, &headers) {
        Ok(t) => t,
        Err(e) => return message(&st, StatusCode::INTERNAL_SERVER_ERROR, "Error", &esc(&e)),
    };
    let ctx = json!({
        "user": user.as_ref().map(user_json),
        "app": app_path(&st),
        "csrf": csrf,
        "next": "/",
        "login": "",
        "error": null,
        "sign_in": sign_in_context(&st, "/", false),
    });
    page(&st, StatusCode::OK, "landing.html", ctx, set.as_slice())
}

#[derive(Deserialize)]
struct SignInQuery {
    next: Option<String>,
    /// `?password`: show the password form even when passwords are off
    /// (administrators keep it).
    password: Option<String>,
}

/// `GET /sign-in`.
async fn sign_in_page(State(st): St, headers: HeaderMap, Query(q): Query<SignInQuery>) -> Response {
    let next = safe_next(q.next.as_deref());
    if session_user(&st, &headers).await.is_some() {
        return redirect(&next, &[]);
    }
    if st.config().single_user.is_some() {
        return link_only(&st);
    }
    let show_password = q.password.is_some();
    if st.site.cfg.sign_in.auto_redirect && !st.passwords_allowed() && !show_password {
        let m = methods(&st, &next, false);
        if let [only] = m.as_slice()
            && let Some(url) = only["url"].as_str()
        {
            return redirect(url, &[]);
        }
    }
    sign_in_form(
        &st,
        &headers,
        StatusCode::OK,
        &next,
        "",
        None,
        show_password,
    )
}

fn sign_in_form(
    st: &Server,
    headers: &HeaderMap,
    status: StatusCode,
    next: &str,
    login: &str,
    error: Option<&str>,
    show_password: bool,
) -> Response {
    let (csrf, set) = match form_token(st, headers) {
        Ok(t) => t,
        Err(e) => return message(st, StatusCode::INTERNAL_SERVER_ERROR, "Error", &esc(&e)),
    };
    let ctx = json!({
        "csrf": csrf,
        "next": next,
        "login": login,
        "error": error,
        "sign_in": sign_in_context(st, next, show_password),
    });
    page(st, status, "sign-in.html", ctx, set.as_slice())
}

#[derive(Deserialize)]
struct SignInForm {
    #[serde(default)]
    login: String,
    #[serde(default)]
    password: String,
    next: Option<String>,
    #[serde(default)]
    csrf: String,
}

/// `POST /sign-in`: the password form.
async fn sign_in_post(
    State(st): St,
    Peer(peer): Peer,
    headers: HeaderMap,
    Form(f): Form<SignInForm>,
) -> Response {
    let next = safe_next(f.next.as_deref());
    if !form_ok(&st, &headers, &f.csrf) {
        return sign_in_form(
            &st,
            &headers,
            StatusCode::FORBIDDEN,
            &next,
            &f.login,
            Some("This page had expired. Sign in again."),
            false,
        );
    }
    let user = match st
        .check_password(&f.login, f.password, peer.map(|p: SocketAddr| p.ip()))
        .await
    {
        Ok(u) => u,
        Err(e) => {
            let mut r = sign_in_form(
                &st,
                &headers,
                e.status,
                &next,
                &f.login,
                Some(&sentence(&e.message)),
                false,
            );
            if let Some(s) = e.retry_after
                && let Ok(v) = s.to_string().parse()
            {
                r.headers_mut().insert(header::RETRY_AFTER, v);
            }
            return r;
        }
    };
    let token = match st.new_session(&user, "browser: sign-in page").await {
        Ok(t) => t,
        Err(e) => return message(&st, e.status, "Sign-in failed", &esc(&e.message)),
    };
    st.audit_as(
        &user,
        "login",
        json!({ "client": "sign-in page", "session": "browser" }),
    )
    .await;
    redirect(&next, &[st.session_cookie(Some(&token))])
}

#[derive(Deserialize)]
struct GuestForm {
    next: Option<String>,
    #[serde(default)]
    csrf: String,
}

/// `POST /sign-in/guest`: "Try it as a guest" (`[guests]`).
async fn guest_post(
    State(st): St,
    Peer(peer): Peer,
    headers: HeaderMap,
    Form(f): Form<GuestForm>,
) -> Response {
    let next = safe_next(f.next.as_deref());
    if !form_ok(&st, &headers, &f.csrf) {
        return sign_in_form(
            &st,
            &headers,
            StatusCode::FORBIDDEN,
            &next,
            "",
            Some("This page had expired. Try again."),
            false,
        );
    }
    let user = match st.new_guest(peer.map(|p: SocketAddr| p.ip())).await {
        Ok(u) => u,
        Err(e) => {
            let mut r = sign_in_form(
                &st,
                &headers,
                e.status,
                &next,
                "",
                Some(&sentence(&e.message)),
                false,
            );
            if let Some(s) = e.retry_after
                && let Ok(v) = s.to_string().parse()
            {
                r.headers_mut().insert(header::RETRY_AFTER, v);
            }
            return r;
        }
    };
    let token = match st.new_session(&user, "browser: guest").await {
        Ok(t) => t,
        Err(e) => return message(&st, e.status, "Sign-in failed", &esc(&e.message)),
    };
    redirect(&next, &[st.session_cookie(Some(&token))])
}

#[derive(Deserialize)]
struct SignOutForm {
    #[serde(default)]
    csrf: String,
}

/// `POST /sign-out`: end the browser's session.
async fn sign_out(State(st): St, headers: HeaderMap, Form(f): Form<SignOutForm>) -> Response {
    if !form_ok(&st, &headers, &f.csrf) {
        return message(
            &st,
            StatusCode::FORBIDDEN,
            "Not signed out",
            "<p>This page had expired. <a href=\"/\">Go back</a> and sign out again.</p>",
        );
    }
    if let Some(t) = session_token(&headers) {
        let hash = auth::token_hash(t);
        if let Ok(Some(user)) = st.db.user_for_token(&hash).await {
            st.audit_as(&user, "logout", json!({ "session": "browser" }))
                .await;
        }
        let _ = st.db.revoke_token(&hash).await;
    }
    let (to, forget) = crate::sso::sign_out(&st, &headers).await;
    let to = to.as_deref().unwrap_or("/");
    let cookies: Vec<String> = [st.session_cookie(None)]
        .into_iter()
        .chain(forget)
        .collect();
    redirect(to, &cookies)
}

/// A home page's data with something in every section, for `theme check`.
fn sample_home() -> Value {
    use patina_core::home::*;
    let slide = RecentSlide {
        project: "p1".into(),
        project_name: "Biopsies".into(),
        slide: "s1".into(),
        slide_name: "Case 12 H&E".into(),
        at: "2026-12-15T09:00:00Z".into(),
    };
    let h = HomeSummary {
        server: "Patina".into(),
        user: HomeUser {
            login: "alice".into(),
            name: "Alice Example".into(),
            admin: true,
        },
        continue_with: Some(slide.clone()),
        studies: vec![
            json!({ "id": "st-1", "title": "Ki-67 reads", "status": "open",
            "role": "reader", "cases": 20 }),
        ],
        projects: vec![HomeProject {
            id: "p1".into(),
            name: "Biopsies".into(),
            group: "lab".into(),
            level: "read-annotate".into(),
            owner: "alice".into(),
            slides: 3,
            ..Default::default()
        }],
        recent: vec![slide],
        help: HomeHelp {
            docs: Some("/docs/".into()),
            mcp: "https://patina.example.org/mcp".into(),
        },
        admin: Some(HomeAdmin {
            users: 3,
            groups: 1,
            providers: vec!["hospital".into()],
        }),
        ..Default::default()
    };
    serde_json::to_value(h).unwrap_or_default()
}

/// `GET /home`: what to do next, for the person signed in.
async fn home_page(State(st): St, headers: HeaderMap) -> Response {
    let Some(user) = session_user(&st, &headers).await else {
        return redirect("/sign-in?next=%2Fhome", &[]);
    };
    if let Some(r) = terms_gate(&st, &user, "/home").await {
        return r;
    }
    let origin = crate::home::origin(&st, &headers);
    let home = match crate::home::summary(&st, &user, &origin).await {
        Ok(h) => h,
        Err(e) => {
            return message(
                &st,
                StatusCode::INTERNAL_SERVER_ERROR,
                "Home is not available",
                &format!("<p>{}</p>", esc(&e.message)),
            );
        }
    };
    let (csrf, set) = match form_token(&st, &headers) {
        Ok(t) => t,
        Err(e) => return message(&st, StatusCode::INTERNAL_SERVER_ERROR, "Error", &esc(&e)),
    };
    let mut sections = st.site.cfg.home.sections.clone();
    if user.admin {
        sections.push("admin".into());
    }
    let ctx = json!({
        "user": user_json(&user),
        "csrf": csrf,
        "home": home,
        "app": app_path(&st),
        "sections": sections,
    });
    page(&st, StatusCode::OK, "home.html", ctx, set.as_slice())
}

/// Send someone who has yet to accept the terms of use to them first,
/// then on to `next`.
async fn terms_gate(st: &Server, user: &User, next: &str) -> Option<Response> {
    match st.terms_pending(user).await {
        Ok(None) => None,
        Ok(Some(_)) => {
            let q: String =
                openidconnect::url::form_urlencoded::byte_serialize(next.as_bytes()).collect();
            Some(redirect(&format!("/terms?next={q}"), &[]))
        }
        Err(e) => Some(message(
            st,
            e.status,
            "Error",
            &format!("<p>{}</p>", esc(&e.message)),
        )),
    }
}

#[derive(Deserialize)]
struct TermsQuery {
    next: Option<String>,
}

/// `GET /terms`: the terms of use, with Accept for someone signed in who
/// has not accepted them yet.
async fn terms_page(State(st): St, headers: HeaderMap, Query(q): Query<TermsQuery>) -> Response {
    let next = safe_next(q.next.as_deref().or(Some("/home")));
    terms_form(&st, &headers, StatusCode::OK, &next, None).await
}

async fn terms_form(
    st: &Server,
    headers: &HeaderMap,
    status: StatusCode,
    next: &str,
    error: Option<&str>,
) -> Response {
    let Some(terms) = st.site.terms() else {
        return message(
            st,
            StatusCode::NOT_FOUND,
            "No terms of use",
            "<p>This server has no terms of use.</p>",
        );
    };
    let user = session_user(st, headers).await;
    let accepted = match &user {
        Some(u) => match st.db.terms_accepted(u.id, &terms.version).await {
            Ok(a) => a,
            Err(e) => {
                return message(
                    st,
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Error",
                    &esc(&e.to_string()),
                );
            }
        },
        None => None,
    };
    let (csrf, set) = match form_token(st, headers) {
        Ok(t) => t,
        Err(e) => return message(st, StatusCode::INTERNAL_SERVER_ERROR, "Error", &esc(&e)),
    };
    let ctx = json!({
        "user": user.as_ref().map(user_json),
        "csrf": csrf,
        "next": next,
        "accepted": accepted,
        "error": error,
        "terms": {
            "version": terms.version,
            "title": terms.title,
            "intro": st.site.cfg.terms.intro,
        },
        "body": terms.html,
    });
    page(st, status, "terms.html", ctx, set.as_slice())
}

#[derive(Deserialize)]
struct TermsForm {
    #[serde(default)]
    csrf: String,
    #[serde(default)]
    version: String,
    next: Option<String>,
}

/// `POST /terms`: accept the terms of use, then go on.
async fn terms_post(State(st): St, headers: HeaderMap, Form(f): Form<TermsForm>) -> Response {
    let next = safe_next(f.next.as_deref().or(Some("/home")));
    let Some(user) = session_user(&st, &headers).await else {
        return redirect("/sign-in?next=%2Fterms", &[]);
    };
    if !form_ok(&st, &headers, &f.csrf) {
        return terms_form(
            &st,
            &headers,
            StatusCode::FORBIDDEN,
            &next,
            Some("This page had expired. Read the terms and accept them again."),
        )
        .await;
    }
    match st.accept_terms(&user, &f.version, "sign-in page").await {
        Ok(()) => redirect(&next, &[]),
        Err(e) => terms_form(&st, &headers, e.status, &next, Some(&sentence(&e.message))).await,
    }
}

/// A slide drawn small for the home page: its thumbnail, or a plain
/// placeholder when it has none yet (an `<img>` can't fall back under the
/// pages' CSP).
async fn home_thumbnail(
    State(st): St,
    headers: HeaderMap,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> Response {
    const PLACEHOLDER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 3"><rect width="4" height="3" fill="#8884"/></svg>"##;
    let Some(user) = session_user(&st, &headers).await else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Ok((_, _, h)) = st.visible(&user, &p).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match crate::regions::thumbnail(&st, &user, &h, &s).await {
        Ok(Some(png)) => (
            [
                (header::CONTENT_TYPE, "image/png"),
                (header::CACHE_CONTROL, "private, max-age=300"),
            ],
            png,
        )
            .into_response(),
        _ => (
            [
                (header::CONTENT_TYPE, "image/svg+xml"),
                (header::CACHE_CONTROL, "private, max-age=60"),
            ],
            PLACEHOLDER,
        )
            .into_response(),
    }
}

/// `GET /theme/{path}`.
async fn theme_file(State(st): St, UrlPath(path): UrlPath<String>) -> Response {
    match st.site.file(&path) {
        Some((bytes, kind)) => (
            [
                (header::CONTENT_TYPE, kind),
                (header::CACHE_CONTROL, "public, max-age=300"),
            ],
            bytes.into_owned(),
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The server's pages.
pub fn routes(server: Arc<Server>) -> Router {
    Router::new()
        .route("/", get(landing))
        .route("/sign-in", get(sign_in_page).post(sign_in_post))
        .route("/sign-in/guest", post(guest_post))
        .route("/sign-out", post(sign_out))
        .route("/home", get(home_page))
        .route("/terms", get(terms_page).post(terms_post))
        .route("/home/thumbnails/{p}/{s}", get(home_thumbnail))
        .route("/theme/{*path}", get(theme_file))
        .with_state(server)
}

/// The browser build at `/app/`: `/app/x` is the build folder's `x`.
/// Where the build holds the HTML shell (`shell/index.html`, from
/// `scripts/build-web.sh`), `/app/` is the shell, which signs in, shows
/// Home and draws the viewer's panels itself, and the classic viewer
/// (trunk's `index.html`, drawn wholly in egui) is `/app/classic.html`.
/// Without the shell, `/app/` is the classic viewer. Either way the classic
/// page is served in the site's frame ([`app_index`]).
pub fn app_routes(server: Arc<Server>, dir: PathBuf) -> Router {
    let index = dir.join("index.html");
    let shell = dir.join("shell").join("index.html");
    let svc = folder_service("/app", dir);
    let frame = move |st: State<Arc<Server>>, headers: HeaderMap| {
        let index = index.clone();
        async move { app_index(st, headers, index).await }
    };
    let front = if shell.is_file() {
        get(move || {
            let shell = shell.clone();
            async move { shell_index(&shell) }
        })
    } else {
        get(frame.clone())
    };
    Router::new()
        .route("/app", get(|| async { redirect("/app/", &[]) }))
        .route("/app/", front.clone())
        .route("/app/index.html", front)
        .route("/app/classic.html", get(frame))
        .with_state(server)
        .route_service("/app/{*rest}", svc)
        .layer(axum::middleware::from_fn(app_cache))
}

/// The HTML shell's page, as `/app/`. Its scripts and styles live under
/// `/app/shell/`, so the same file works at either address.
fn shell_index(path: &std::path::Path) -> Response {
    match std::fs::read(path) {
        Ok(b) => ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], b).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// How long browsers keep the browser build's files. Files whose names
/// carry a content hash (trunk's `patina-<hash>_bg.wasm`, the shell's
/// `assets/index-<hash>.js`) never change, so they are kept for a year and
/// not asked about again: the 5 MB viewer downloads once per release, and
/// the shell can fetch it in the background on Home knowing it stays
/// cached. Everything else (`index.html`, `patina.js`) is checked each time.
async fn app_cache(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let hashed = hashed_asset(req.uri().path());
    let mut res = next.run(req).await;
    if res.status().is_success() && !res.headers().contains_key(header::CACHE_CONTROL) {
        let v = if hashed {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(v));
    }
    res
}

/// True for a file with a build hash in its name: anything in the shell's
/// `assets/` folder (Vite names every file there by its content), and
/// trunk's files, whose stem ends in `-` and 16 hex digits, as in
/// `patina-9d549413c5c794ef_bg.wasm`.
fn hashed_asset(path: &str) -> bool {
    if path.starts_with("/app/shell/assets/") {
        return true;
    }
    let name = path.rsplit('/').next().unwrap_or("");
    let stem = name.split('.').next().unwrap_or("");
    let stem = stem.strip_suffix("_bg").unwrap_or(stem);
    let Some((_, hash)) = stem.rsplit_once('-') else {
        return false;
    };
    hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The documentation site (`mdbook build` output) at `/docs/`.
pub fn docs_routes(dir: PathBuf) -> Router {
    let svc = folder_service("/docs", dir);
    Router::new()
        .route("/docs", get(|| async { redirect("/docs/", &[]) }))
        .route_service("/docs/", svc.clone())
        .route_service("/docs/{*rest}", svc)
}

/// The folder `dir` served under `prefix`: `prefix/x` is the folder's `x`.
fn folder_service(
    prefix: &'static str,
    dir: PathBuf,
) -> impl tower::Service<
    axum::extract::Request,
    Response = Response<tower_http::services::fs::ServeFileSystemResponseBody>,
    Error = std::convert::Infallible,
    Future = impl Send,
> + Clone
+ Send
+ Sync
+ 'static {
    use tower::ServiceBuilder;
    let files = tower_http::services::ServeDir::new(dir).append_index_html_on_directories(true);
    ServiceBuilder::new()
        .map_request(move |mut req: axum::extract::Request| {
            let pq = req
                .uri()
                .path_and_query()
                .map(|p| p.as_str())
                .unwrap_or("/");
            let rest = pq.strip_prefix(prefix).unwrap_or(pq);
            let rest = if rest.is_empty() || rest.starts_with('?') {
                format!("/{rest}")
            } else {
                rest.to_owned()
            };
            if let Ok(u) = rest.parse() {
                *req.uri_mut() = u;
            }
            req
        })
        .service(files)
}

/// The viewer's page, `/app/`: the browser build's `index.html` with the
/// site's name, stylesheets and header strip (`app-frame.html`) put in,
/// so signing in does not leave the deployer's look behind.
async fn app_index(State(st): State<Arc<Server>>, headers: HeaderMap, index: PathBuf) -> Response {
    let Ok(page) = std::fs::read_to_string(&index) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let user = session_user(&st, &headers).await;
    if let Some(u) = &user
        && let Some(r) = terms_gate(&st, u, "/app/").await
    {
        return r;
    }
    let (csrf, set) = match user.as_ref().map(|_| form_token(&st, &headers)) {
        Some(Ok(t)) => t,
        Some(Err(e)) => return message(&st, StatusCode::INTERNAL_SERVER_ERROR, "Error", &esc(&e)),
        None => (String::new(), None),
    };
    let mut ctx = st.site.base_context();
    ctx["user"] = user.as_ref().map(user_json).unwrap_or(Value::Null);
    ctx["csrf"] = json!(csrf);
    let frame = match st.site.render("app-frame.html", ctx) {
        Ok(f) => f,
        Err(e) => {
            log::error!("{e}");
            String::new()
        }
    };
    let mut head = String::from(
        "<link rel=\"stylesheet\" href=\"/theme/app-frame.css\">\n\
         <link rel=\"stylesheet\" href=\"/theme/vars.css\">\n",
    );
    if st.site.has_custom_css() {
        head += "<link rel=\"stylesheet\" href=\"/theme/custom.css\">\n";
    }
    let page = page
        .replacen(
            "<title>Patina</title>",
            &format!("<title>{}</title>", esc(st.site.name())),
            1,
        )
        .replacen(
            "href=\"/theme/favicon.svg\"",
            &format!("href=\"/theme/{}\"", esc(&st.site.cfg.favicon)),
            1,
        )
        .replacen("</head>", &format!("{head}</head>"), 1);
    let page = match page
        .find("<body")
        .and_then(|b| page[b..].find('>').map(|e| b + e + 1))
    {
        Some(at) => format!("{}\n{frame}{}", &page[..at], &page[at..]),
        None => page,
    };
    let mut r = (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        page,
    )
        .into_response();
    if let Some(c) = set
        && let Ok(v) = header::HeaderValue::from_str(&c)
    {
        r.headers_mut().append(header::SET_COOKIE, v);
    }
    r
}

pub(crate) fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// "wrong login or password" -> "Wrong login or password."
fn sentence(s: &str) -> String {
    let mut c = s.chars();
    let mut out: String = match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    };
    if !out.ends_with('.') {
        out.push('.');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_stays_on_this_server() {
        assert_eq!(safe_next(Some("/app/#project=p")), "/app/#project=p");
        assert_eq!(safe_next(Some("//evil.example/")), "/");
        assert_eq!(safe_next(Some("/\\evil.example")), "/");
        assert_eq!(safe_next(Some("https://evil.example/")), "/");
        assert_eq!(safe_next(Some("/a\nb")), "/");
        assert_eq!(safe_next(None), "/");
    }

    #[test]
    fn theme_paths_stay_in_the_folder() {
        assert!(safe_relative("logo.svg").is_some());
        assert!(safe_relative("img/hero.jpg").is_some());
        assert!(safe_relative("../secret").is_none());
        assert!(safe_relative("/etc/passwd").is_none());
        assert!(safe_relative("a/../../b").is_none());
        assert!(safe_relative("").is_none());
    }

    #[test]
    fn markdown_escapes_html_unless_allowed() {
        let t = "Hello <script>x()</script> *there*";
        assert!(!markdown(t, false).contains("<script>"));
        assert!(markdown(t, false).contains("<em>there</em>"));
        assert!(markdown(t, true).contains("<script>"));
    }

    #[test]
    fn built_in_templates_render() {
        let site = Site::new(SiteConfig::default(), false).unwrap();
        assert_eq!(site.check(), Vec::<String>::new());
    }

    /// Some jobs give the number that failed, others a list saying which. The
    /// page has to open with both.
    #[test]
    fn home_says_what_failed_in_every_kind_of_job() {
        let site = Site::new(SiteConfig::default(), false).unwrap();
        let line = |done: usize, total: usize, result: Value| {
            let mut home = sample_home();
            home["jobs"] = json!([{ "label": "Job", "state": "done", "done": done,
                "total": total, "result": result }]);
            let page = site
                .render(
                    "home.html",
                    json!({ "user": { "login": "alice", "name": "Alice" }, "csrf": "x",
                        "app": "/app/", "sections": ["work", "projects"], "home": home }),
                )
                .unwrap();
            let rest = page.split_once("<li>Job <span class=\"muted\">").unwrap().1;
            rest.split_once("</span>").unwrap().0.trim().to_owned()
        };
        // A PHI check and slide QC count the slides that failed.
        let phi = |checked: usize, failed: usize| json!({ "checked": checked, "failed": failed });
        assert_eq!(line(3, 3, phi(3, 0)), "done · 3/3");
        assert_eq!(line(3, 3, phi(2, 1)), "done · 2/3 · 1 failed");
        assert_eq!(line(3, 3, phi(0, 3)), "no slides checked · 3 failed");
        let qc = json!({ "measured": 0, "failed": 2 });
        assert_eq!(line(2, 2, qc), "no slides measured · 2 failed");
        // An import lists the files that failed, and counts its progress in
        // something else.
        let import = json!({ "stored": 7, "failed": ["a.dcm: 503", "b.dcm: 503"] });
        assert_eq!(line(9, 9, import), "done · 9/9 · 2 failed");
        assert_eq!(
            line(9, 9, json!({ "stored": 9, "failed": [] })),
            "done · 9/9"
        );
        assert_eq!(line(4, 4, Value::Null), "done · 4/4");
    }

    #[test]
    fn accent_must_be_a_colour() {
        let bad = SiteConfig {
            accent: Some("red; } body { display: none".into()),
            ..Default::default()
        };
        assert!(Site::new(bad, false).is_err());
        let good = SiteConfig {
            accent: Some("#8a4b2a".into()),
            ..Default::default()
        };
        let s = Site::new(good, false).unwrap();
        let (css, _) = s.file("vars.css").unwrap();
        assert!(String::from_utf8_lossy(&css).contains("--accent: #8a4b2a"));
    }
}

#[cfg(test)]
mod app_cache_tests {
    use super::hashed_asset;

    #[test]
    fn build_hashes_are_recognised() {
        assert!(hashed_asset("/app/patina-9d549413c5c794ef_bg.wasm"));
        assert!(hashed_asset("/app/patina-a7732476efa20d58.js"));
        assert!(hashed_asset("/app/shell/assets/index-C5C6F9Yc.js"));
        assert!(hashed_asset("/app/shell/assets/index-DYyutkqu.css"));
        assert!(!hashed_asset("/app/patina.js"));
        assert!(!hashed_asset("/app/index.html"));
        assert!(!hashed_asset("/app/shell/"));
        assert!(!hashed_asset("/app/look-ahead.js"));
    }
}
