//! The server state and the `/api/v1` routes.
//!
//! Every route but `/api/v1/server` and `/api/v1/auth/login` needs a
//! sign-in token. Every project route works out the caller's [`Access`] to
//! the project from its group and checks it with the shared policy in
//! `patina_core::access`, the same function the desktop app uses to grey
//! out what is forbidden. A project the caller may not see answers 404, as
//! if it did not exist.

use crate::error::ErrorBody;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::extract::{FromRequestParts, Path as UrlPath, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use base64::Engine as _;
use patina_core::clinical::Table;
use patina_core::project::{
    AnnotationSet, Dataset, DisplaySettings, NewSlide, ProjectInfo, ProjectStore, Restored, Slide,
    SlideQuery, SlideRef, SlideUpdate, Tag, TrashEntry,
};
use patina_core::{
    Access, Action, GroupRole, PatinaError, PermissionLevel, RevisionInfo, SlideInfo,
    SyntheticSource, TileKey, TileSource,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::annotations;
use crate::auth;
use crate::db::{self, AuditEntry, Db, Group, Member, Membership, ProjectRow, User};
use crate::docs::{Lock, ShortTerm};
use crate::error::{ApiError, ApiResult};
use crate::pixels;
use crate::records::ProjectContents;
use crate::sso::Peer;
use crate::stores::Stores;

/// Encoded tiles kept in memory, across all slides.
pub const TILE_CACHE_BYTES: u64 = 512 << 20;
/// Open slide readers kept.
pub const OPEN_SLIDES: u64 = 64;

/// URIs of the generated demo slides, as the desktop app names them.
pub const DEMO_URI: &str = "patina:demo";
pub const DEMO_MULTIPLEX_URI: &str = "patina:demo-multiplex";

/// How the server runs.
#[derive(Clone, Default)]
pub struct Config {
    /// Holds `server.db` and `projects/`.
    pub data_dir: PathBuf,
    /// Shown in the desktop app's source list.
    pub name: String,
    /// Folders whose slide files members may add to projects. Admins may
    /// add any file the server can read.
    pub slide_roots: Vec<PathBuf>,
    /// `patina serve`: one account, which owns everything.
    pub single_user: Option<String>,
    /// Slide files served to anyone at `/slides/...` (the prototype routes).
    pub open_slides: pixels::Slides,
    /// The browser build (a `trunk build` output folder), served at `/app/`.
    pub web_dir: Option<PathBuf>,
    /// The documentation site (`mdbook build` output), served at `/docs/`.
    pub docs_dir: Option<PathBuf>,
    /// How long browser sessions last, and whether their cookie is marked
    /// `Secure` (HTTPS, or behind an HTTPS proxy).
    pub sessions: SessionPolicy,
    /// Where people reach the server, such as `https://patina.example.org`;
    /// single sign-on redirects back here. `None`: the request's own host.
    pub public_url: Option<String>,
    /// Password and single sign-on settings (`[auth]` in the config file).
    pub auth: crate::oidc::AuthConfig,
    /// Where the server keeps detection models (downloaded from where
    /// their authors publish them). `None` is `models` in `data_dir`, or in
    /// `[database] shared`.
    /// `PATINA_MODELS` folders are searched too.
    pub models_dir: Option<PathBuf>,
    /// Analysis jobs run at once; more wait in a queue. 0 means 1. Each
    /// job uses every core, so more than one rarely helps.
    pub analysis_workers: usize,
    /// The PHI check (`[phi]` in the config file).
    pub phi: crate::phi::PhiConfig,
    /// The landing and sign-in pages (`[site]` in the config file).
    pub site: crate::site::SiteConfig,
    /// Read the theme's templates on every request (`--theme-dev`), so
    /// edits show on reload.
    pub theme_dev: bool,
    /// Where slides may come from (`[slides]`).
    pub slides: crate::limits::SlidesConfig,
    /// What each person may store and ask for (`[limits]`).
    pub limits: crate::limits::LimitsConfig,
    /// Trying the server without an account (`[guests]`).
    pub guests: crate::limits::GuestsConfig,
    /// `"cloudflare"`: trust `CF-Connecting-IP` on requests from this
    /// computer. `"worker"`: take requests only from the site in front of
    /// the server (`[server] trusted_proxy`).
    pub trusted_proxy: Option<String>,
    /// The secret that site adds (`[server] proxy_secret_file`).
    pub proxy_secret_file: Option<PathBuf>,
    /// Refuse every change but signing in and out (`[server] read_only`).
    pub read_only: bool,
    /// Jobs run by workers near the data (`[jobs]`).
    pub jobs: crate::worker::JobsConfig,
    /// The DICOM archive for radiology studies (`[dicom]`).
    pub dicom: crate::dicomweb::DicomConfig,
    /// The log of who looked at what (`[access_log]`).
    pub access_log: crate::access_log::AccessLogConfig,
    /// Set by [`crate::phi_mode::apply`].
    pub phi_mode: bool,
    /// What AI agents may see (`[agents]`).
    pub agents: crate::agents::AgentsConfig,
    /// Who projects can be shared with (`[sharing]`).
    pub sharing: crate::shares::SharingConfig,
    /// Where the records are kept (`[database]`).
    pub database: crate::stores::DatabaseConfig,
}

impl Config {
    /// The folder of files that are opened by their path, so can't be in the
    /// database: models and de-identified copies.
    pub(crate) fn shared_dir(&self) -> PathBuf {
        match &self.database.shared {
            Some(d) => self.data_dir.join(d),
            None => self.data_dir.clone(),
        }
    }
}

/// Browser sign-in sessions: an HttpOnly cookie holding a server token, so
/// page scripts never see a credential. Single sign-on (OIDC) will create
/// the same kind of session after the identity provider's redirect.
#[derive(Clone, Debug)]
pub struct SessionPolicy {
    /// A session ends after this long unused.
    pub idle_secs: u64,
    /// A session ends this long after sign-in, used or not.
    pub max_secs: u64,
    /// Tokens from `POST /auth/login` end by the same rules. Off: they last
    /// until signed out, which scripts and workers rely on.
    pub password_tokens_end: bool,
    /// Mark the cookie `Secure` and use the `__Host-` name. Needed for
    /// anything but plain HTTP on this computer.
    pub secure: bool,
}

impl Default for SessionPolicy {
    fn default() -> Self {
        Self {
            idle_secs: 12 * 3600,
            max_secs: 7 * 24 * 3600,
            password_tokens_end: false,
            secure: false,
        }
    }
}

/// One-time codes that sign a browser in, for `patina serve`'s sign-in link:
/// hash to user id.
const SIGN_IN_LINK: &str = "sign_in_link";
const LINK_LASTS: std::time::Duration = std::time::Duration::from_secs(600);

/// The session cookie over HTTPS: `__Host-` means the browser only accepts
/// it Secure, for this host alone, on path `/`.
pub const SECURE_COOKIE: &str = "__Host-patina_session";
/// The session cookie over plain HTTP (`patina serve` on this computer).
pub const PLAIN_COOKIE: &str = "patina_session";
/// Cookie-authenticated requests that change anything must carry this
/// header. Browsers will not send a custom header to another site without
/// that site's CORS consent, which this server never gives.
pub const CSRF_HEADER: &str = "x-patina-csrf";

/// Set by the server's MCP endpoint on the calls it makes for an agent, so
/// routes can hold agents to rules people are not held to (agents only
/// tighten a PHI status). A client that sets it only limits itself.
pub const AGENT_HEADER: &str = "x-patina-agent";

/// Fingerprint of the stored detections bytes, sent on `GET .../detections`
/// so browsers that request the compact `format=4` form still know the
/// stored fingerprint for conditional Undo saves (#753).
pub const FINGERPRINT_HEADER: &str = "x-patina-fingerprint";

/// How many bytes an answer is once unpacked, for a page to show how far a
/// long download is.
pub const BYTES_HEADER: &str = "x-patina-bytes";

/// A project's contents, open for one person.
pub(crate) struct Handle {
    /// The project's id.
    pub(crate) id: String,
    /// Records changes as made by that person.
    pub(crate) store: Arc<dyn ProjectStore>,
    short_term: ShortTerm,
}

impl Handle {
    /// Writes hold this, so that what a call reads and then writes is not
    /// changed by another in between, on this server or on another copy.
    pub(crate) async fn lock(&self) -> patina_core::Result<Lock> {
        self.short_term.lock(&format!("project {}", self.id)).await
    }
}

pub(crate) type TileBytes = Arc<(&'static str, Vec<u8>)>;

pub struct Server {
    pub db: Db,
    /// Who looked at what; `None` when `[access_log]` turns it off.
    pub access: Option<Arc<crate::access_log::AccessLog>>,
    /// With `trusted_proxy = "worker"`, what the site in front must send.
    pub(crate) proxy: Option<crate::limits::ProxySecret>,
    /// The hash of the token of the machines started for a job
    /// (`[jobs] token_file`).
    pub(crate) machines: Option<String>,
    cfg: Config,
    contents: Arc<dyn ProjectContents>,
    /// What every copy of the server has to know for a while: one-time
    /// sign-in codes, failed sign-ins, who is changing a project.
    pub(crate) short_term: ShortTerm,
    /// The parts of jobs that several machines share.
    pub(crate) parts: crate::parts::Parts,
    pub(crate) sources: moka::sync::Cache<String, Arc<dyn TileSource>>,
    pub(crate) tiles: moka::sync::Cache<(String, u32, u64, u64), TileBytes>,
    /// Failed password sign-ins, per account and per address.
    throttle: crate::throttle::Throttle,
    /// Requests per caller (`[limits.rate]`).
    pub(crate) rate: crate::limits::RateLimiter,
    /// Projects whose use was recorded lately, so a busy project is not
    /// written to the database on every request.
    touched: moka::sync::Cache<String, ()>,
    /// Single sign-on: providers, and sign-ins in progress.
    pub(crate) sso: crate::sso::Broker,
    /// Told when `POST /server/stop` asks a `patina serve` server to stop.
    stop: Arc<tokio::sync::Notify>,
    /// Open windows and tabs that the user's agents can drive.
    pub viewers: crate::viewers::Viewers,
    /// Who is on which slide now.
    pub here: crate::here::Here,
    /// The landing and sign-in pages.
    pub site: crate::site::Site,
    /// Background analysis: cell detection, measuring, model downloads.
    pub jobs: Arc<crate::jobs::Jobs>,
    /// Detectors the server can run: one per model in its model folders,
    /// plus any added with [`Server::add_detector`].
    pub(crate) detectors: std::sync::RwLock<Vec<Arc<dyn patina_core::Detector>>>,
    /// Added by code rather than found in the model folders; kept across
    /// rescans.
    pub(crate) extra_detectors: Mutex<Vec<Arc<dyn patina_core::Detector>>>,
    /// Outlines anatomy in place of the networks, in tests.
    pub(crate) outliner: std::sync::RwLock<Option<Arc<dyn patina_anatomy::run::Outliner>>>,
    /// Channel statistics of multichannel images, by file, worked out once
    /// (`GET /api/v1/images/{i}/stats`).
    pub(crate) channel_stats: moka::sync::Cache<String, Arc<Vec<patina_core::ChannelStats>>>,
    /// The DICOM archive behind `/dicomweb` (`[dicom]`), opened when first
    /// needed.
    pub(crate) dicom: crate::dicomweb::Archive,
    /// Public studies kept on this server's storage.
    pub(crate) copies: Arc<patina_catalog::Copies>,
    /// The Imaging Data Commons index, built when first searched.
    pub(crate) idc: crate::idc::IdcIndex,
    /// Thumbnails being made (`GET .../thumbnail`).
    pub(crate) thumbs: crate::regions::Thumbs,
    /// People's own accounts elsewhere (`[slides] own_accounts`).
    pub(crate) personal: Option<crate::personal::Personal>,
}

/// Refuse a slide that is read with one person's own account, wherever what is
/// read would reach others in the project ([`crate::personal`]).
pub fn not_personal(uri: &str) -> Result<(), String> {
    if patina_slide::is_account_url(uri) {
        return Err(format!(
            "{uri}: each person needs their own access to this dataset, so the server does not work on its slides for the whole project. Do this in the desktop app, in a project on your own computer"
        ));
    }
    Ok(())
}

/// Open a slide by the URI a project stores: a file path, or a demo URI. For
/// nobody in particular, so not one that needs a person's own account
/// ([`Server::open_for`]).
pub fn open_uri(uri: &str) -> patina_core::Result<Arc<dyn TileSource>> {
    not_personal(uri).map_err(patina_core::PatinaError::Unsupported)?;
    match uri {
        DEMO_URI => Ok(Arc::new(SyntheticSource::demo())),
        DEMO_MULTIPLEX_URI => Ok(Arc::new(SyntheticSource::demo_multiplex())),
        uri if uri.starts_with(patina_core::SYNTHETIC_URI) => SyntheticSource::from_uri(uri)
            .map(|s| Arc::new(s) as Arc<dyn TileSource>)
            .ok_or_else(|| {
                patina_core::PatinaError::Unsupported(format!(
                    "{uri}: a synthetic slide is patina:synthetic?size=WxH[&channels=N][&tile=T]"
                ))
            }),
        path => patina_slide::open(path),
    }
}

/// The URL path a client opens a project slide at; `patina-remote`'s
/// `HttpSource` appends `/info`, `/tiles/...` and `/associated/...`.
/// `[site.sign_in] order` names only `password` and configured providers.
fn check_sign_in_order(cfg: &Config) -> Result<(), String> {
    for m in &cfg.site.sign_in.order {
        if m != "password" && !cfg.auth.oidc.iter().any(|p| &p.id == m) {
            return Err(format!(
                "[site.sign_in] order: {m:?} is not \"password\" or the id of an [[auth.oidc]] provider"
            ));
        }
    }
    Ok(())
}

pub fn slide_url(project: &str, slide: &str) -> String {
    format!("/api/v1/projects/{project}/slides/{slide}")
}

/// The URL path of a server-wide image (`crate::db` image tables);
/// `patina-remote`'s `HttpSource` appends `/info`, `/tiles/...` and
/// `/associated/...`, as for a project slide.
pub fn image_url(image: &str) -> String {
    format!("/api/v1/images/{image}")
}

/// The job list, kept in `stores`; in memory only if that cannot be opened.
fn open_jobs(workers: usize, stores: &Stores, seen: ShortTerm) -> crate::jobs::Jobs {
    let kept = stores.jobs().map_err(|e| e.to_string());
    match kept.and_then(|r| crate::jobs::Jobs::with_records(workers, r, seen)) {
        Ok(j) => j,
        Err(e) => {
            log::error!("jobs are kept in memory only: {e}");
            crate::jobs::Jobs::new(workers)
        }
    }
}

impl Server {
    pub fn new(cfg: Config) -> patina_core::Result<Self> {
        let stores = cfg.database.open(&cfg.data_dir)?;
        Self::with_stores(cfg, &stores)
    }

    /// A server whose records are in `stores`, whatever `[database]` says.
    pub fn with_stores(cfg: Config, stores: &Stores) -> patina_core::Result<Self> {
        let short_term = stores.short_term();
        let sso =
            crate::sso::Broker::new(&cfg.auth, short_term.clone()).map_err(PatinaError::Backend)?;
        let site = crate::site::Site::new(cfg.site.clone(), cfg.theme_dev)
            .map_err(PatinaError::Backend)?
            .with_local_docs(cfg.docs_dir.is_some());
        check_sign_in_order(&cfg).map_err(PatinaError::Backend)?;
        let personal = crate::personal::Personal::new(&cfg, !short_term.is_alone())
            .map_err(PatinaError::Backend)?;
        let proxy = crate::limits::ProxySecret::from_config(&cfg).map_err(PatinaError::Backend)?;
        let machines = cfg.jobs.machines_token().map_err(PatinaError::Backend)?;
        crate::compute::check(&cfg.jobs.compute).map_err(PatinaError::Backend)?;
        let (db, contents) = (stores.db()?, stores.contents()?);
        let jobs = open_jobs(cfg.analysis_workers.max(1), stores, short_term.clone());
        let access = if cfg.access_log.enabled {
            let log = stores.access_log(&cfg.access_log)?;
            Some(Arc::new(log))
        } else {
            log::warn!("no access log is kept ([access_log] enabled = false)");
            None
        };
        let mut s = Self::with_db(cfg, db, contents, jobs, short_term, sso, site);
        s.access = access;
        s.proxy = proxy;
        s.personal = personal;
        s.machines = machines;
        s.parts = crate::parts::Parts::new(stores.files());
        s.dicom.set(&s.cfg, stores.archive());
        crate::sync::wait(async {
            if s.db.images_are_new().await {
                s.link_all_images().await;
            }
        });
        Ok(s)
    }

    /// Note that someone used project `p`, at most once an hour.
    pub(crate) async fn touch(&self, project: &str) {
        if self.touched.contains_key(project) {
            return;
        }
        self.touched.insert(project.to_owned(), ());
        if let Err(e) = self.db.touch_project(project).await {
            log::warn!("project activity: {e}");
        }
    }

    /// When a personal project will be deleted for want of use
    /// (`[limits] idle_days`), if it will.
    pub(crate) async fn expires_at(&self, row: &ProjectRow) -> Option<String> {
        let idle = self.cfg.limits.idle()?;
        if !self.db.is_personal_group(row.group.id).await.ok()? {
            return None;
        }
        let last = self.db.last_activity(&row.uuid).await.ok()??;
        let at = patina_core::time::parse_rfc3339(&last)?;
        Some(patina_core::time::rfc3339(
            at + i64::try_from(idle.as_secs()).ok()?,
        ))
    }

    /// Delete personal projects unused for `[limits] idle_days`: each goes
    /// to the server's trash, as a deleted project does, and the audit log
    /// says why. Returns the projects deleted.
    pub async fn expire_idle_projects(&self) -> Vec<String> {
        let Some(idle) = self.cfg.limits.idle() else {
            return Vec::new();
        };
        let Some(now) = patina_core::time::now_secs() else {
            return Vec::new();
        };
        let cutoff =
            patina_core::time::rfc3339(now - i64::try_from(idle.as_secs()).unwrap_or(i64::MAX));
        let mut gone = Vec::new();
        for p in self
            .db
            .idle_personal_projects(&cutoff)
            .await
            .unwrap_or_default()
        {
            let Ok(Some(row)) = self.db.project(&p).await else {
                continue;
            };
            match self.trash_project(&row).await {
                Ok(()) => {
                    let detail =
                        json!({ "file": row.file, "idle_days": self.cfg.limits.idle_days });
                    if let Err(e) = self
                        .db
                        .audit("patina-server", "project_expired", Some(&p), None, detail)
                        .await
                    {
                        log::error!("audit log: {e}");
                    }
                    gone.push(p);
                }
                Err(e) => log::warn!("could not delete idle project {p}: {}", e.message),
            }
        }
        gone
    }

    /// Make a guest account (`[guests]`): no password, a personal group
    /// when the server gives them, limited per address and per hour.
    pub(crate) async fn new_guest(&self, peer: Option<std::net::IpAddr>) -> ApiResult<User> {
        let g = &self.cfg.guests;
        if !g.enabled {
            return Err(ApiError::forbidden("This server has no guest access"));
        }
        if self.cfg.read_only {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "This server is read-only for now; try again later",
            ));
        }
        let busy = |what: &str| {
            let mut e = ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                format!("Too many guests {what}; try again later, or sign in"),
            );
            e.retry_after = Some(3600);
            e
        };
        let hour = patina_core::time::now_secs().unwrap_or(0) / 3600;
        let mut counts = vec![format!("hour {hour}")];
        counts.extend(peer.map(|ip| format!("address {ip}")));
        let limits = [
            (g.per_hour, "this hour"),
            (g.per_address_per_day, "from this address today"),
        ];
        let day = std::time::Duration::from_secs(24 * 3600);
        let full = self
            .short_term
            .change_all("guests", &counts, day, |all: &mut [Option<u32>]| {
                for (n, (most, when)) in all.iter().zip(limits) {
                    if most > 0 && n.unwrap_or(0) >= most {
                        return Some(when);
                    }
                }
                for n in all {
                    *n = Some(n.unwrap_or(0) + 1);
                }
                None
            })
            .await?;
        if let Some(when) = full {
            return Err(busy(when));
        }
        let login = format!("guest-{}", &auth::token_hash(&auth::new_token()?)[..10]);
        let user = self
            .db
            .create_user(&login, "Guest", None, false)
            .await
            .map_err(ApiError::bad)?;
        self.db.add_guest(user.id).await?;
        self.ensure_personal_group(&user).await?;
        self.audit(&user, "guest_created", None, None, json!({}))
            .await;
        Ok(user)
    }

    /// Switch off guest accounts whose sign-ins have all ended: they have
    /// no password, so nobody can use them again. Their projects expire
    /// like anyone's. Returns how many.
    pub async fn close_finished_guests(&self) -> usize {
        let Some(now) = patina_core::time::now_secs() else {
            return 0;
        };
        // Give a new guest a minute to finish signing in.
        let before = patina_core::time::rfc3339(now - 60);
        let mut n = 0;
        for id in self.db.finished_guests(&before).await.unwrap_or_default() {
            match self.db.set_disabled(id, true).await {
                Ok(()) => n += 1,
                Err(e) => log::warn!("could not close guest {id}: {e}"),
            }
        }
        n
    }

    /// Drop the oldest saved annotation versions beyond
    /// `[limits] max_revisions_per_slide`.
    pub(crate) async fn prune_revisions(&self, project: &str, slide: &str) {
        let keep = self.cfg.limits.max_revisions_per_slide;
        if keep > 0
            && let Err(e) = self.db.prune_revisions(project, slide, keep).await
        {
            log::warn!("annotation history: {e}");
        }
    }

    /// Take a project off the server: its file moves to `trash/`.
    pub(crate) async fn trash_project(&self, row: &ProjectRow) -> ApiResult<()> {
        let p = &row.uuid;
        self.touched.invalidate(p);
        self.db.remove_project(p).await?;
        self.db.delete_project_workflows(p).await?;
        self.db.delete_project_figures(p).await?;
        self.db.delete_project_findings(p).await?;
        self.contents.trash(&row.file).await?;
        self.release_project_dicom(p).await;
        Ok(())
    }

    /// The person's own group (`[limits] personal_groups`), made the
    /// first time it is needed. Administrators have none: what they make
    /// is the server's own, shared and kept.
    pub(crate) async fn ensure_personal_group(&self, user: &User) -> ApiResult<Option<Group>> {
        if !self.cfg.limits.personal_groups || user.admin {
            return Ok(None);
        }
        if let Some(g) = self.db.personal_group(user.id).await? {
            return Ok(Some(g));
        }
        let base = crate::limits::personal_group_name(&user.login);
        let mut name = base.clone();
        let mut n = 2;
        while self.db.group_by_name(&name).await.is_ok() {
            name = format!("{base}-{n}");
            n += 1;
        }
        let g = self
            .db
            .create_group(
                &name,
                &format!("{}'s own projects", user.login),
                PermissionLevel::Private,
            )
            .await?;
        self.db.set_member(g.id, user.id, GroupRole::Owner).await?;
        self.db.set_personal_group(g.id, user.id).await?;
        self.audit(
            user,
            "group_create",
            None,
            Some(&g.name),
            json!({ "personal": true }),
        )
        .await;
        Ok(Some(g))
    }

    /// Check the annotations `user` would own on a slide after a save
    /// against `[limits]`. Returns their size when the server keeps count
    /// of it, to record once the save is done.
    pub(crate) async fn check_annotation_limits(
        &self,
        user: &User,
        project: &str,
        slide: &str,
        features: &Value,
    ) -> ApiResult<Option<u64>> {
        let l = &self.cfg.limits;
        if user.admin
            || (l.max_features_per_slide == 0
                && l.max_vertices_per_feature == 0
                && l.max_annotation_mb_per_user == 0)
        {
            return Ok(None);
        }
        let mine: Vec<&Value> = features["features"]
            .as_array()
            .map(|fs| {
                fs.iter()
                    .filter(|f| annotations::owner_of(f) == Some(user.login.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        crate::limits::check_annotations(l, &mine).map_err(ApiError::forbidden)?;
        if l.max_annotation_mb_per_user == 0 {
            return Ok(None);
        }
        let bytes: u64 = mine.iter().map(|f| f.to_string().len() as u64).sum();
        let others = self
            .db
            .annotation_usage_except(&user.login, project, slide)
            .await?;
        let cap = l.max_annotation_mb_per_user << 20;
        if others + bytes > cap {
            return Err(ApiError::forbidden(format!(
                "This server keeps at most {} MB of annotations per person, and this save would \
                 take you past it; delete some annotations first",
                l.max_annotation_mb_per_user
            )));
        }
        Ok(Some(bytes))
    }

    /// Link every project's slides to their images: once, on the first
    /// start of a server that had projects before images existed.
    async fn link_all_images(&self) {
        let Ok(rows) = self.db.projects().await else {
            return;
        };
        for row in rows {
            let linked = match self.handle(&row, &row.owner).await {
                Ok(h) => self.sync_images(&row.uuid, &h).await,
                Err(e) => Err(e),
            };
            if let Err(ApiError { message: e, .. }) = linked {
                eprintln!(
                    "patina-server: could not link project {} to images: {e}",
                    row.uuid
                );
            }
        }
    }

    /// Make project `p`'s image links match its slides, after anything that
    /// adds, removes or moves slides.
    pub(crate) async fn sync_images(&self, p: &str, h: &Handle) -> ApiResult<()> {
        let pairs: Vec<(String, String)> = h
            .store
            .list_slides(&p_id(h))
            .await?
            .into_iter()
            .map(|s| (s.id, s.uri))
            .collect();
        self.db.sync_image_links(p, &pairs).await?;
        Ok(())
    }

    /// What a slide file holds (levels, pixel size, channels): from its
    /// image when the server has opened it before, else by opening it now
    /// (and keeping the answer on the image).
    pub(crate) async fn known_info(&self, uri: &str) -> Result<SlideInfo, String> {
        if let Ok(Some(img)) = self.db.image_by_uri(uri).await
            && let Some(info) = img
                .info
                .as_deref()
                .and_then(|j| serde_json::from_str(j).ok())
        {
            return Ok(info);
        }
        let u = uri.to_owned();
        let info = tokio::task::spawn_blocking(move || open_uri(&u).map(|s| s.info().clone()))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        if let Ok(j) = serde_json::to_string(&info) {
            let _ = self.db.set_image_info(uri, &j).await;
        }
        Ok(info)
    }

    /// The URL a client opens a project slide at: its image's, when it has
    /// one, so every project using the same file shares one set of tile
    /// URLs (and caches).
    pub(crate) fn client_slide_url(
        &self,
        links: &HashMap<String, String>,
        project: &str,
        slide: &str,
    ) -> String {
        match links.get(slide) {
            Some(image) => image_url(image),
            None => slide_url(project, slide),
        }
    }

    /// May `user` see `image`? Yes when it is linked from a project they
    /// can see. Server administrators see every image.
    pub(crate) async fn image_visible(&self, user: &User, image: &str) -> ApiResult<db::ImageRow> {
        let not_found = || ApiError::not_found(format!("image {image}"));
        let row = self.db.image(image).await?.ok_or_else(not_found)?;
        if user.admin {
            return Ok(row);
        }
        let mut seen = std::collections::HashSet::new();
        for (p, _) in self.db.image_users(image).await? {
            if !seen.insert(p.clone()) {
                continue;
            }
            if let Some(prow) = self.db.project(&p).await?
                && self.access(user, &prow).await?.allows(Action::View)
            {
                return Ok(row);
            }
        }
        Err(not_found())
    }

    fn with_db(
        cfg: Config,
        db: Db,
        contents: Arc<dyn ProjectContents>,
        jobs: crate::jobs::Jobs,
        short_term: ShortTerm,
        sso: crate::sso::Broker,
        site: crate::site::Site,
    ) -> Self {
        // A check made under older PHI rules counts as stale.
        patina_phi::register_versions();
        jobs.set_targets(cfg.jobs.compute.clone());
        let s = Self {
            access: None,
            proxy: None,
            machines: None,
            jobs: Arc::new(jobs),
            throttle: crate::throttle::Throttle::new(
                cfg.auth.rate_limit.clone(),
                short_term.clone(),
            ),
            rate: crate::limits::RateLimiter::new(cfg.limits.rate.clone()),
            touched: moka::sync::Cache::builder()
                .max_capacity(100_000)
                .time_to_live(std::time::Duration::from_secs(3600))
                .build(),
            stop: Arc::new(tokio::sync::Notify::new()),
            viewers: crate::viewers::Viewers::new(short_term.clone()),
            here: crate::here::Here::new(short_term.clone()),
            copies: {
                // `patina serve` keeps its data in `server` inside the
                // desktop app's settings folder, and uses the app's copies.
                let app = cfg
                    .data_dir
                    .parent()
                    .filter(|_| cfg.data_dir.file_name().is_some_and(|n| n == "server"));
                let also: Vec<PathBuf> = app.map(PathBuf::from).into_iter().collect();
                let c = patina_catalog::Copies::open(&cfg.data_dir, &also);
                c.start();
                c
            },
            detectors: std::sync::RwLock::new(Vec::new()),
            extra_detectors: Mutex::new(Vec::new()),
            outliner: std::sync::RwLock::new(None),
            db,
            parts: crate::parts::Parts::new(Arc::new(crate::docs::Folder::new(&cfg.data_dir))),
            cfg,
            sso,
            site,
            contents,
            short_term,
            sources: moka::sync::Cache::builder()
                .max_capacity(OPEN_SLIDES)
                .time_to_idle(std::time::Duration::from_secs(600))
                .build(),
            tiles: moka::sync::Cache::builder()
                .weigher(|_, v: &TileBytes| v.1.len().try_into().unwrap_or(u32::MAX))
                .max_capacity(TILE_CACHE_BYTES)
                .build(),
            channel_stats: moka::sync::Cache::builder().max_capacity(1000).build(),
            dicom: Default::default(),
            idc: Default::default(),
            thumbs: Default::default(),
            personal: None,
        };
        s.rescan_models();
        s
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// How many slides are held open, each with what was read of it.
    pub fn open_slides(&self) -> u64 {
        self.sources.run_pending_tasks();
        self.sources.entry_count()
    }

    /// Make sure the single account, its private group and a sign-in token
    /// exist, and write the token to `local-token` in the data folder, so
    /// the desktop app on the same computer can sign in without a password.
    /// Returns the token.
    pub async fn setup_single_user(&self, login: &str) -> patina_core::Result<String> {
        let user = match self.db.user_by_login(login).await {
            Ok(u) => u,
            Err(PatinaError::NotFound(_)) => self.db.create_user(login, login, None, true).await?,
            Err(e) => return Err(e),
        };
        let group = match self.db.group_by_name("Personal").await {
            Ok(g) => g,
            Err(PatinaError::NotFound(_)) => {
                self.db
                    .create_group("Personal", "Your own projects", PermissionLevel::Private)
                    .await?
            }
            Err(e) => return Err(e),
        };
        self.db
            .set_member(group.id, user.id, GroupRole::Owner)
            .await?;
        // Agents get a token of their own, so `claude mcp add` keeps
        // working across restarts and the app's token can change alone.
        self.token_file(user.id, "mcp-token", "agents").await?;
        self.token_file(user.id, "local-token", "local").await
    }

    /// The token in `file` in the data folder, kept while it still signs
    /// in as `user`; otherwise a new one, written there (readable by the
    /// user only). Delete the file for a new token.
    async fn token_file(&self, user: i64, file: &str, name: &str) -> patina_core::Result<String> {
        let path = self.cfg.data_dir.join(file);
        if let Ok(old) = std::fs::read_to_string(&path) {
            let old = old.trim();
            if !old.is_empty()
                && let Some(u) = self.db.user_for_token(&auth::token_hash(old)).await?
                && u.id == user
            {
                return Ok(old.to_owned());
            }
        }
        let token = auth::new_token()?;
        self.db
            .add_token(user, &auth::token_hash(&token), name)
            .await?;
        patina_core::files::write_private(&path, &token)?;
        Ok(token)
    }

    /// Resolves once `POST /server/stop` has asked this server to stop.
    pub fn stopped(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let stop = self.stop.clone();
        async move { stop.notified().await }
    }

    /// A one-time code that signs a browser in as `login` within ten
    /// minutes, for a sign-in link (`/app/#sign-in=CODE`).
    pub async fn sign_in_code(&self, login: &str) -> patina_core::Result<String> {
        let user = self.db.user_by_login(login).await?;
        let code = auth::new_token()?;
        self.short_term
            .put(SIGN_IN_LINK, &auth::token_hash(&code), &user.id, LINK_LASTS)
            .await?;
        Ok(code)
    }

    /// The project's contents, with changes recorded as made by `by`.
    pub(crate) async fn handle(&self, row: &ProjectRow, by: &str) -> ApiResult<Arc<Handle>> {
        Ok(Arc::new(Handle {
            id: row.uuid.clone(),
            store: self.contents.open(&row.file, by).await?,
            short_term: self.short_term.clone(),
        }))
    }

    pub(crate) async fn access(&self, user: &User, row: &ProjectRow) -> ApiResult<Access> {
        let role = self.db.role(row.group.id, user.id).await?;
        // Whom it changes nothing for is not looked up.
        let shared = if user.admin
            || role == Some(GroupRole::Owner)
            || (role.is_none() && self.cfg.sharing() != crate::shares::Sharing::Anyone)
        {
            None
        } else {
            self.db.shared_level(&row.uuid, user.id).await?
        };
        Ok(Access {
            user: user.login.clone(),
            owner: row.owner.clone(),
            group: Some(row.group.name.clone()),
            level: Some(row.group.level),
            role,
            admin: user.admin,
            shared,
        })
    }

    /// The project, if the caller may see it.
    /// Live sync: tell the open windows of everyone who can see project
    /// `p` that slide `s` changed (`what` and details in `note`), so they
    /// look again rather than at their next check.
    pub(crate) async fn notify_changed(&self, p: &str, s: &str, note: Value) {
        if let Some(others) = &self.viewers.others {
            others.changed(p, s, &note);
        }
        if note["what"] == "detections" {
            self.here.cells_saved(p, s, &note).await;
        }
        self.notify_here(p, s, note).await;
    }

    /// [`Self::notify_changed`], only for the windows connected to this copy
    /// of the server.
    pub(crate) async fn notify_here(&self, p: &str, s: &str, mut note: Value) {
        note["type"] = "changed".into();
        note["project"] = p.into();
        note["slide"] = s.into();
        let mut may = std::collections::HashSet::new();
        for uid in self.viewers.users() {
            if let Ok(u) = self.db.user_by_id(uid).await
                && self.visible(&u, p).await.is_ok()
            {
                may.insert(uid);
            }
        }
        self.viewers.broadcast(|uid| may.contains(&uid), &note);
    }

    pub(crate) async fn visible(
        &self,
        user: &User,
        project: &str,
    ) -> ApiResult<(ProjectRow, Access, Arc<Handle>)> {
        let not_found = || ApiError::not_found(format!("project {project}"));
        let row = self.db.project(project).await?.ok_or_else(not_found)?;
        let access = self.access(user, &row).await?;
        if !access.allows(Action::View) {
            return Err(not_found());
        }
        let h = self.handle(&row, &user.login).await?;
        self.touch(project).await;
        Ok((row, access, h))
    }

    /// The project for a change that needs `action`, locked for writing.
    pub(crate) async fn writable(
        &self,
        user: &User,
        project: &str,
        action: Action,
    ) -> ApiResult<(Arc<Handle>, Lock, Access)> {
        let (_, access, h) = self.visible(user, project).await?;
        access.check(action).map_err(ApiError::forbidden)?;
        let guard = h.lock().await?;
        Ok((h, guard, access))
    }

    pub(crate) async fn audit_as(&self, user: &User, action: &str, detail: Value) {
        self.audit(user, action, None, None, detail).await;
    }

    /// May people sign in with a password? Administrators always may.
    pub(crate) fn passwords_allowed(&self) -> bool {
        !self.cfg.auth.disable_passwords
    }

    /// A new session token for `user`: it ends after the session policy's
    /// idle time unused, and at its maximum age.
    pub(crate) async fn new_session(&self, user: &User, name: &str) -> ApiResult<String> {
        let token = auth::new_token()?;
        let p = &self.cfg.sessions;
        let expires = patina_core::time::now_secs()
            .map(|now| patina_core::time::rfc3339(now + p.max_secs as i64));
        self.db
            .add_session(
                user.id,
                &auth::token_hash(&token),
                name,
                expires.as_deref(),
                Some(p.idle_secs),
            )
            .await?;
        Ok(token)
    }

    pub(crate) async fn check_password(
        &self,
        login: &str,
        password: String,
        peer: Option<std::net::IpAddr>,
    ) -> ApiResult<User> {
        check_password(self, login, password, peer).await
    }

    pub(crate) async fn audit(
        &self,
        user: &User,
        action: &str,
        project: Option<&str>,
        target: Option<&str>,
        detail: Value,
    ) {
        if let Err(e) = self
            .db
            .audit(&user.login, action, project, target, detail)
            .await
        {
            log::error!("audit log: {e}");
        }
    }

    /// Whether `uri` is a streamed slide address from a public dataset in this
    /// server's catalog.
    fn in_public_catalog(&self, uri: &str) -> bool {
        if !patina_slide::is_stream_url(uri) || patina_slide::is_account_url(uri) {
            return false;
        }
        self.catalog_entries()
            .iter()
            .any(|e| e.owns_public_stream_url(uri))
    }

    /// May a member add this slide file? Admins may add anything readable.
    fn check_slide_path(&self, user: &User, uri: &str) -> ApiResult<()> {
        if self.personal.is_none() {
            not_personal(uri).map_err(ApiError::forbidden)?;
        }
        // A catalog-only server takes public datasets alone, from anyone.
        if self.cfg.slides.sources == crate::limits::SlideSources::Catalog {
            return self
                .cfg
                .slides
                .allows(uri, self.in_public_catalog(uri))
                .map_err(ApiError::forbidden);
        }
        if uri == DEMO_URI
            || uri == DEMO_MULTIPLEX_URI
            || SyntheticSource::is_synthetic_uri(uri)
            || user.admin
        {
            return Ok(());
        }
        // A storage location set up in server.toml is open to members, as
        // the --slides folders are; resolving refuses paths that climb out.
        if patina_slide::locations::is_location_url(uri) {
            return patina_slide::locations::resolve(uri)
                .map(|_| ())
                .map_err(|e| ApiError::forbidden(e.to_string()));
        }
        // Public datasets in the server's catalog are open to members too,
        // just as the server's own catalog load allows them.
        if self.in_public_catalog(uri) {
            return Ok(());
        }
        // Any other remote address is for administrators, not a path on disk.
        if uri.contains("://") || patina_slide::is_stream_url(uri) {
            return Err(ApiError::forbidden(format!(
                "{uri} is not in the server's catalog; only an administrator may add other remote addresses"
            )));
        }
        let p = Path::new(uri)
            .canonicalize()
            .map_err(|e| ApiError::bad(format!("{uri}: {e}")))?;
        let ok = self
            .cfg
            .slide_roots
            .iter()
            .filter_map(|r| r.canonicalize().ok())
            .any(|r| p.starts_with(r));
        if ok {
            Ok(())
        } else {
            Err(ApiError::forbidden(format!(
                "{uri} is outside the server's slide folders"
            )))
        }
    }
}

pub(crate) type St = State<Arc<Server>>;

// ---- the caller ----

/// The signed-in user, from `Authorization: Bearer <token>`, the browser's
/// session cookie, or on DICOMweb addresses `Authorization: Basic` with the
/// token as the password.
pub struct Caller {
    pub user: User,
    pub(crate) token_hash: String,
}

impl Caller {
    /// The hash of the token or session the request came with.
    pub(crate) fn token_hash(&self) -> &str {
        &self.token_hash
    }
}

/// The token in an `Authorization: Basic` header: the password, whatever
/// the user name says. DICOM programs such as 3D Slicer can send nothing
/// else. It is a sign-in token, never the account's password, so this
/// opens no way round single sign-on or the sign-in throttle.
fn basic_token(value: &str) -> Option<String> {
    let (scheme, rest) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(rest.trim())
        .ok()?;
    let text = String::from_utf8(raw).ok()?;
    let (_, token) = text.split_once(':')?;
    (!token.is_empty()).then(|| token.to_owned())
}

/// Whether `path` is in a project's DICOMweb service.
fn is_dicomweb(path: &str) -> bool {
    path.strip_prefix("/api/v1/projects/")
        .and_then(|p| p.split('/').nth(1))
        == Some("dicomweb")
}

/// The request's token, and whether a browser may have sent it by itself
/// (the session cookie, or remembered Basic credentials), so that changes
/// need the CSRF check.
fn token_of(parts: &Parts) -> Option<(Cow<'_, str>, bool)> {
    find_token(&parts.headers, parts.uri.path())
}

/// The hash of the token a request carries, if it carries one.
pub(crate) fn request_token_hash(headers: &axum::http::HeaderMap, path: &str) -> Option<String> {
    find_token(headers, path).map(|(t, _)| auth::token_hash(&t))
}

fn find_token<'a>(headers: &'a axum::http::HeaderMap, path: &str) -> Option<(Cow<'a, str>, bool)> {
    if let Some(v) = headers.get(header::AUTHORIZATION)
        && let Ok(s) = v.to_str()
    {
        if let Some(t) = s.strip_prefix("Bearer ") {
            return Some((t.trim().into(), false));
        }
        if is_dicomweb(path)
            && let Some(t) = basic_token(s)
        {
            // Browsers name the page's origin on every change they send;
            // DICOM programs never do.
            return Some((t.into(), headers.contains_key(header::ORIGIN)));
        }
    }
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';'))
        .find_map(|c| {
            let (k, v) = c.trim().split_once('=')?;
            (k == SECURE_COOKIE || k == PLAIN_COOKIE).then_some((v.into(), true))
        })
}

/// Refuse a change the browser may have signed by itself that lacks the CSRF header.
fn check_csrf(parts: &Parts) -> ApiResult<()> {
    let safe = matches!(
        parts.method,
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    );
    if safe || parts.headers.contains_key(CSRF_HEADER) {
        Ok(())
    } else {
        Err(ApiError::forbidden(format!(
            "browser requests that change data need the {CSRF_HEADER} header"
        )))
    }
}

impl FromRequestParts<Arc<Server>> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &Arc<Server>) -> ApiResult<Self> {
        let (token, automatic) =
            token_of(parts).ok_or_else(|| ApiError::unauthorized("sign in first"))?;
        if automatic {
            check_csrf(parts)?;
        }
        let hash = auth::token_hash(&token);
        let who = parts.extensions.get::<crate::access_log::Who>().cloned();
        let Some(user) = st.db.user_for_token(&hash).await? else {
            // A token the server never issued is a typo or a token for
            // another server, not an expired sign-in (N41).
            return Err(ApiError::unauthorized(if st.db.token_known(&hash).await? {
                "the sign-in has expired; sign in again"
            } else {
                "invalid token: this server did not issue it (check the token, or the server address)"
            }));
        };
        if !terms_exempt(parts.uri.path())
            && let Some(t) = st.terms_pending(&user).await?
        {
            return Err(ApiError::terms_required(&t.title));
        }
        if let Some(w) = who {
            w.set(&user.login, &hash);
        }
        Ok(Caller {
            user,
            token_hash: hash,
        })
    }
}

/// `Option<Caller>`: nobody when the request carries no token; a token
/// that doesn't work is still refused.
impl axum::extract::OptionalFromRequestParts<Arc<Server>> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &Arc<Server>) -> ApiResult<Option<Self>> {
        if token_of(parts).is_none() {
            return Ok(None);
        }
        <Caller as FromRequestParts<Arc<Server>>>::from_request_parts(parts, st)
            .await
            .map(Some)
    }
}

/// API calls that work before the terms of use are accepted: who is
/// signed in, the terms themselves, and signing in and out.
fn terms_exempt(path: &str) -> bool {
    matches!(
        path,
        "/api/v1/me" | "/api/v1/terms" | "/api/v1/terms/accept"
    ) || path.starts_with("/api/v1/auth/")
}

impl Server {
    /// The terms of use, when `user` has yet to accept their current
    /// version.
    pub async fn terms_pending(&self, user: &User) -> ApiResult<Option<Arc<crate::site::Terms>>> {
        let Some(t) = self.site.terms() else {
            return Ok(None);
        };
        Ok(self
            .db
            .terms_accepted(user.id, &t.version)
            .await?
            .is_none()
            .then_some(t))
    }
}

// ---- server and sign-in ----

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
    /// Sign-in methods: `password`, `oidc` and `guest`.
    pub sign_in: Vec<String>,
    pub single_user: bool,
    /// Single sign-on providers, in the order to show them.
    #[serde(default)]
    pub providers: Vec<crate::oidc::ProviderInfo>,
    /// Terms of use everyone accepts before using the server
    /// (`GET /api/v1/terms` has the text).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terms: Option<TermsVersion>,
    /// Where slides come from: `files`, or `catalog` on a server that
    /// takes public datasets only (`[slides] sources`).
    #[serde(default = "files")]
    pub slide_sources: String,
    /// The PHI rules this server checks slides under. A desktop app judges
    /// whether a check on this server is out of date by these, not its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phi_rules: Option<PhiRulesVersion>,
    /// The server refuses every change (`[server] read_only`, or a
    /// published read-only snapshot): clients hide editing and analysis.
    #[serde(default)]
    pub read_only: bool,
    /// The server takes slides that each person reads with their own Hugging
    /// Face account (`[slides] own_accounts`).
    #[serde(default)]
    pub own_accounts: bool,
    /// The server is set up for patient data (`[server] phi_mode`).
    #[serde(default)]
    pub phi_mode: bool,
    /// What AI agents may see here: `any` (what their user may),
    /// `approved` (slides that can hold patient data only for approved AI
    /// connections) or `off`.
    #[serde(default = "any")]
    pub agents: String,
    /// Who projects can be shared with (`[sharing]`).
    #[serde(default = "no_sharing")]
    pub sharing: crate::shares::Sharing,
    /// Nobody signs in: every request is anonymous (a published read-only
    /// snapshot, `patina-server publish-static`). Clients skip sign-in.
    #[serde(default)]
    pub anonymous: bool,
    /// The largest request body taken, in bytes (`[limits]
    /// max_request_mb`), so a client can say that something is too big
    /// before it prepares or downloads it.
    #[serde(default)]
    pub max_request_bytes: u64,
}

/// The PHI rules a server checks slides under.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PhiRulesVersion {
    /// The field rules' version, such as `2026-12-15.1`.
    pub rules: String,
    /// The ink rules, starting with their date.
    pub ink: String,
}

fn no_sharing() -> crate::shares::Sharing {
    crate::shares::Sharing::Off
}

fn any() -> String {
    "any".into()
}

fn files() -> String {
    "files".into()
}

/// Which terms of use a server asks people to accept.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct TermsVersion {
    /// Changes whenever the terms change.
    pub version: String,
    pub title: String,
}

#[utoipa::path(
    get,
    path = "/api/v1/server",
    tag = "server",
    summary = "The server: name, version and how to sign in",
    responses((status = 200, body = ServerInfo)),
    security(())
)]
pub(crate) async fn server_info(State(st): St) -> Json<ServerInfo> {
    let providers = st.sso.providers();
    let mut sign_in = Vec::new();
    if st.passwords_allowed() {
        sign_in.push("password".into());
    }
    if !providers.is_empty() {
        sign_in.push("oidc".into());
    }
    if st.cfg.guests.enabled {
        sign_in.push("guest".into());
    }
    Json(ServerInfo {
        name: st.cfg.name.clone(),
        version: env!("CARGO_PKG_VERSION").into(),
        sign_in,
        single_user: st.cfg.single_user.is_some(),
        providers,
        terms: st.site.terms().map(|t| TermsVersion {
            version: t.version.clone(),
            title: t.title.clone(),
        }),
        phi_rules: patina_core::phi_rules::current().map(|c| PhiRulesVersion {
            rules: c.rules,
            ink: c.ink,
        }),
        slide_sources: match st.cfg.slides.sources {
            crate::limits::SlideSources::Files => "files".into(),
            crate::limits::SlideSources::Catalog => "catalog".into(),
        },
        read_only: st.cfg.read_only,
        own_accounts: st.personal.is_some(),
        phi_mode: st.cfg.phi_mode,
        agents: st.cfg.agents.name().into(),
        sharing: st.cfg.sharing(),
        anonymous: false,
        max_request_bytes: st.cfg.limits.max_request_bytes() as u64,
    })
}

/// Browser sign-in: a login and password, a one-time code from a
/// sign-in link, or (`guest`, on a server with `[guests]`) a new guest.
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SessionLogin {
    #[serde(default)]
    login: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    code: Option<String>,
    /// Try the server as a new guest instead of signing in.
    #[serde(default)]
    guest: bool,
    #[serde(default)]
    client: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Login {
    login: String,
    password: String,
    /// What the token is for, such as "Patina on laptop".
    #[serde(default)]
    client: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct LoginReply {
    token: String,
    user: User,
}

/// Check a login and password; a wrong login takes as long as a wrong
/// password, and failures are audited. After repeated failures for the
/// login or from `peer`, attempts must wait ([`crate::throttle`]) and are
/// refused with 429 without the password being checked.
async fn check_password(
    st: &Server,
    login: &str,
    password: String,
    peer: Option<std::net::IpAddr>,
) -> ApiResult<User> {
    let attempt = st.throttle.begin(login, peer).await?.map_err(|wait| {
        log::warn!(
            "password sign-in for {:?} slowed down: wait {wait:?}",
            login.trim()
        );
        ApiError::rate_limited(wait)
    })?;
    let found = st.db.password_hash(login.trim()).await?;
    let (user, hash) = match found {
        Some((u, Some(h))) if !u.disabled => (Some(u), h),
        _ => (None, auth::dummy_hash().to_owned()),
    };
    let ok = tokio::task::spawn_blocking(move || auth::verify_password(&password, &hash))
        .await
        .map_err(ApiError::internal)?;
    let Some(user) = user.filter(|_| ok) else {
        let _ = st
            .db
            .audit(login.trim(), "login_failed", None, None, json!({}))
            .await;
        return Err(ApiError::unauthorized("wrong login or password"));
    };
    st.throttle.succeeded(attempt).await?;
    if !st.passwords_allowed() && !user.admin {
        return Err(ApiError::unauthorized(
            "this server signs in through single sign-on only",
        ));
    }
    Ok(user)
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    tag = "auth",
    summary = "Sign in with a password and get a token (desktop app, scripts)",
    request_body = Login,
    responses((status = 200, body = LoginReply), (status = 401, description = "Not signed in", body = ErrorBody), (status = 429, description = "Too many attempts", body = ErrorBody)),
    security(())
)]
pub(crate) async fn login(
    State(st): St,
    Peer(peer): Peer,
    Json(b): Json<Login>,
) -> ApiResult<Json<LoginReply>> {
    let user = check_password(&st, &b.login, b.password, peer.map(|p| p.ip())).await?;
    let token = if st.cfg.sessions.password_tokens_end {
        st.new_session(&user, &b.client).await?
    } else {
        let token = auth::new_token()?;
        st.db
            .add_token(user.id, &auth::token_hash(&token), &b.client)
            .await?;
        token
    };
    st.audit(&user, "login", None, None, json!({ "client": b.client }))
        .await;
    Ok(Json(LoginReply { token, user }))
}

#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    tag = "auth",
    summary = "Revoke the token used for this request",
    responses((status = 204, description = "Signed out"), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn logout(State(st): St, c: Caller) -> ApiResult<StatusCode> {
    st.db.revoke_token(&c.token_hash).await?;
    st.audit(&c.user, "logout", None, None, json!({})).await;
    Ok(StatusCode::NO_CONTENT)
}

impl Server {
    /// A `Set-Cookie` value for a browser session, or one that clears it
    /// when `token` is `None`.
    pub(crate) fn session_cookie(&self, token: Option<&str>) -> String {
        let p = &self.cfg.sessions;
        let (name, secure) = if p.secure {
            (SECURE_COOKIE, "; Secure")
        } else {
            (PLAIN_COOKIE, "")
        };
        let (value, age) = match token {
            Some(t) => (t, p.max_secs),
            None => ("", 0),
        };
        format!("{name}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={age}{secure}")
    }
}

/// `POST /auth/session`: sign in from the browser. The token goes into an
/// HttpOnly cookie and is never returned in the body, so page scripts (and
/// anything injected into the page) cannot read it.
#[utoipa::path(
    post,
    path = "/api/v1/auth/session",
    tag = "auth",
    summary = "Browser sign-in: sets the HttpOnly session cookie",
    request_body = SessionLogin,
    responses((status = 200, description = "Signed in; the cookie is set", body = LoginReply), (status = 401, description = "Not signed in", body = ErrorBody), (status = 429, description = "Too many attempts", body = ErrorBody)),
    security(())
)]
pub(crate) async fn session_login(
    State(st): St,
    Peer(peer): Peer,
    headers: axum::http::HeaderMap,
    Json(b): Json<SessionLogin>,
) -> ApiResult<Response> {
    // Without this a hostile page could sign a visitor in as someone else.
    if !headers.contains_key(CSRF_HEADER) {
        return Err(ApiError::forbidden(format!(
            "browser sign-in needs the {CSRF_HEADER} header"
        )));
    }
    let user = match &b.code {
        None if b.guest => st.new_guest(peer.map(|p| p.ip())).await?,
        Some(code) => {
            let code = auth::token_hash(code);
            let id = st.short_term.take(SIGN_IN_LINK, &code).await?;
            let id = id.ok_or_else(|| {
                ApiError::unauthorized("this sign-in link has expired or was used")
            })?;
            let user = st.db.user_by_id(id).await?;
            if user.disabled {
                return Err(ApiError::unauthorized("this account is disabled"));
            }
            user
        }
        None => check_password(&st, &b.login, b.password, peer.map(|p| p.ip())).await?,
    };
    let token = st
        .new_session(&user, &format!("browser: {}", b.client))
        .await?;
    st.audit(
        &user,
        "login",
        None,
        None,
        json!({ "client": b.client, "session": "browser" }),
    )
    .await;
    let cookie = st.session_cookie(Some(&token));
    Ok((
        [
            (header::SET_COOKIE, cookie),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
        Json(json!({ "user": user })),
    )
        .into_response())
}

/// `POST /auth/sign-in-link`: a new one-time sign-in code for the caller,
/// which signs a browser in as them (`/app/#sign-in=CODE`). `patina serve` asks
/// its running server for one when started again, since its account has no
/// password to type.
#[utoipa::path(
    post,
    path = "/api/v1/auth/sign-in-link",
    tag = "auth",
    summary = "A one-time sign-in link for the browser (10 minutes, single use)",
    responses((status = 200, body = SignInLink), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn new_sign_in_link(State(st): St, c: Caller) -> ApiResult<Json<SignInLink>> {
    let code = st.sign_in_code(&c.user.login).await?;
    st.audit(&c.user, "sign-in-link", None, None, json!({}))
        .await;
    Ok(Json(SignInLink {
        path: format!("/app/#sign-in={code}"),
        code,
    }))
}

/// `POST /server/stop`: stop a `patina serve` server (one account, on this
/// computer), as `patina serve --stop` and the desktop app's "Stop it when
/// I quit Patina" do. Other servers refuse.
#[utoipa::path(
    post,
    path = "/api/v1/server/stop",
    tag = "server",
    summary = "Stop this computer's `patina serve` server",
    responses(
        (status = 204, description = "Stopping"),
        (status = 401, description = "Not signed in", body = ErrorBody),
        (status = 403, description = "Not a `patina serve` server, or not its account", body = ErrorBody)
    )
)]
pub(crate) async fn stop_server(State(st): St, c: Caller) -> ApiResult<StatusCode> {
    if st.cfg.single_user.as_deref() != Some(c.user.login.as_str()) {
        return Err(ApiError::forbidden(
            "only a `patina serve` server can be stopped this way, by its own account",
        ));
    }
    st.audit(&c.user, "server-stop", None, None, json!({}))
        .await;
    st.stop.notify_one();
    Ok(StatusCode::NO_CONTENT)
}

/// A one-time browser sign-in link.
#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct SignInLink {
    /// The one-time code (10 minutes, single use).
    code: String,
    /// The path to open, relative to the server.
    path: String,
}

#[derive(Deserialize, Default, utoipa::ToSchema)]
pub(crate) struct GuestLogin {
    /// What is signing in, such as `patina-desktop`; shown in the account's
    /// sign-ins.
    #[serde(default)]
    client: String,
}

/// `POST /auth/guest`: a new guest account and a token for it, on a server
/// with `[guests]`. Apps and agents keep the token; browsers use the
/// sign-in page's "Try it as a guest", which sets the session cookie.
#[utoipa::path(
    post,
    path = "/api/v1/auth/guest",
    tag = "auth",
    summary = "Try the server as a guest: a new account with no password, and a token",
    request_body = GuestLogin,
    responses((status = 200, description = "Signed in as a new guest", body = LoginReply), (status = 403, description = "No guest access here", body = ErrorBody), (status = 429, description = "Too many guests", body = ErrorBody)),
    security(())
)]
pub(crate) async fn guest_login(
    State(st): St,
    Peer(peer): Peer,
    body: Option<Json<GuestLogin>>,
) -> ApiResult<Json<LoginReply>> {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    let user = st.new_guest(peer.map(|p| p.ip())).await?;
    let token = st
        .new_session(&user, &format!("guest: {}", b.client))
        .await?;
    Ok(Json(LoginReply { token, user }))
}

/// `DELETE /auth/session`: sign out in the browser.
#[utoipa::path(
    delete,
    path = "/api/v1/auth/session",
    tag = "auth",
    summary = "Browser sign-out: ends the session and clears the cookie",
    responses((status = 200, description = "Signed out here; go on to `continue` to end the session at the sign-in provider too", body = SignedOut), (status = 204, description = "Signed out"), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn session_logout(
    State(st): St,
    headers: HeaderMap,
    c: Caller,
) -> ApiResult<Response> {
    st.db.revoke_token(&c.token_hash).await?;
    st.audit(
        &c.user,
        "logout",
        None,
        None,
        json!({ "session": "browser" }),
    )
    .await;
    let (to, forget) = crate::sso::sign_out(&st, &headers).await;
    let cookies = [st.session_cookie(None)].into_iter().chain(forget);
    let cookies = AppendHeaders(cookies.map(|c| (header::SET_COOKIE, c)));
    Ok(match to {
        Some(to) => (cookies, Json(SignedOut { to })).into_response(),
        None => (StatusCode::NO_CONTENT, cookies).into_response(),
    })
}

/// Where the browser goes on to after signing out.
#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct SignedOut {
    #[serde(rename = "continue")]
    to: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Me {
    user: User,
    groups: Vec<Membership>,
    /// The server's terms of use, when it has any, and whether this person
    /// has accepted them. Until they do, other calls fail with
    /// `terms_required`.
    #[serde(skip_serializing_if = "Option::is_none")]
    terms: Option<TermsState>,
}

/// The terms of use and whether the caller has accepted this version.
#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct TermsState {
    version: String,
    title: String,
    /// When they accepted this version; absent if they have not.
    #[serde(skip_serializing_if = "Option::is_none")]
    accepted_at: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/me",
    tag = "users",
    summary = "Who is signed in, and their groups",
    responses((status = 200, body = Me), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn me(State(st): St, c: Caller) -> ApiResult<Json<Me>> {
    let groups = st.db.memberships(c.user.id).await?;
    let terms = match st.site.terms() {
        Some(t) => Some(TermsState {
            accepted_at: st.db.terms_accepted(c.user.id, &t.version).await?,
            version: t.version.clone(),
            title: t.title.clone(),
        }),
        None => None,
    };
    Ok(Json(Me {
        user: c.user,
        groups,
        terms,
    }))
}

/// `GET /terms`: the terms of use.
#[utoipa::path(
    get,
    path = "/api/v1/terms",
    tag = "auth",
    summary = "The server's terms of use (404 when it has none)",
    responses((status = 200, body = crate::site::Terms), (status = 404, description = "No terms", body = ErrorBody)),
    security(())
)]
pub(crate) async fn get_terms(State(st): St) -> ApiResult<Json<crate::site::Terms>> {
    st.site
        .terms()
        .map(|t| Json((*t).clone()))
        .ok_or_else(|| ApiError::not_found("this server has no terms of use"))
}

/// Which version of the terms is being accepted.
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct AcceptTerms {
    /// The version shown to the person; it must still be the current one.
    version: String,
}

/// `POST /terms/accept`: the caller accepts the terms of use.
#[utoipa::path(
    post,
    path = "/api/v1/terms/accept",
    tag = "auth",
    summary = "Accept the terms of use (the version must be the current one)",
    request_body = AcceptTerms,
    responses((status = 204, description = "Accepted"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "No terms", body = ErrorBody), (status = 409, description = "The terms changed; show the new ones", body = ErrorBody))
)]
pub(crate) async fn accept_terms(
    State(st): St,
    c: Caller,
    Json(b): Json<AcceptTerms>,
) -> ApiResult<StatusCode> {
    st.accept_terms(&c.user, &b.version, "api").await?;
    Ok(StatusCode::NO_CONTENT)
}

impl Server {
    /// Record that `user` accepted `version` of the terms, from `client`.
    pub(crate) async fn accept_terms(
        &self,
        user: &User,
        version: &str,
        client: &str,
    ) -> ApiResult<()> {
        let t = self
            .site
            .terms()
            .ok_or_else(|| ApiError::not_found("this server has no terms of use"))?;
        if t.version != version {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "the terms of use have changed; read the new ones and accept them",
            ));
        }
        let first = self.db.terms_accepted(user.id, version).await?.is_none();
        self.db.accept_terms(user.id, version).await?;
        if first {
            self.audit_as(
                user,
                "terms-accept",
                json!({ "version": version, "client": client }),
            )
            .await;
        }
        Ok(())
    }
}

// ---- users and groups ----

pub(crate) fn require_admin(u: &User) -> ApiResult<()> {
    if u.admin {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "only a server administrator can do this",
        ))
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/users",
    tag = "users",
    summary = "All users (administrators)",
    responses((status = 200, body = Vec<User>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody))
)]
pub(crate) async fn list_users(State(st): St, c: Caller) -> ApiResult<Json<Vec<User>>> {
    require_admin(&c.user)?;
    Ok(Json(st.db.list_users().await?))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct NewUser {
    login: String,
    #[serde(default)]
    display_name: String,
    password: String,
    #[serde(default)]
    admin: bool,
}

#[utoipa::path(
    post,
    path = "/api/v1/users",
    tag = "users",
    summary = "Add a user (administrators)",
    request_body = NewUser,
    responses((status = 200, body = User), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody))
)]
pub(crate) async fn create_user(
    State(st): St,
    c: Caller,
    Json(b): Json<NewUser>,
) -> ApiResult<Json<User>> {
    require_admin(&c.user)?;
    let hash = auth::hash_password(&b.password).map_err(ApiError::bad)?;
    let u = st
        .db
        .create_user(&b.login, &b.display_name, Some(&hash), b.admin)
        .await
        .map_err(ApiError::bad)?;
    st.audit(
        &c.user,
        "user_create",
        None,
        Some(&u.login),
        json!({ "admin": b.admin }),
    )
    .await;
    Ok(Json(u))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct UserPatch {
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    disabled: Option<bool>,
}

#[utoipa::path(
    patch,
    path = "/api/v1/users/{login}",
    tag = "users",
    summary = "Change a password or disable a user (administrators)",
    params(("login" = String, Path, description = "The user's login")),
    request_body = UserPatch,
    responses((status = 200, body = User), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn update_user(
    State(st): St,
    c: Caller,
    UrlPath(login): UrlPath<String>,
    Json(b): Json<UserPatch>,
) -> ApiResult<Json<User>> {
    let target = st.db.user_by_login(&login).await?;
    if target.id != c.user.id || b.disabled.is_some() {
        require_admin(&c.user)?;
    }
    if let Some(p) = &b.password {
        let hash = auth::hash_password(p).map_err(ApiError::bad)?;
        // Whoever knew the old password may be signed in with it. The
        // person changing their own stays signed in here.
        let keep = (target.id == c.user.id).then_some(c.token_hash.as_str());
        st.db.set_password_hash(target.id, &hash, keep).await?;
        st.audit(
            &c.user,
            "user_password",
            None,
            Some(&target.login),
            json!({}),
        )
        .await;
    }
    if let Some(d) = b.disabled {
        st.db.set_disabled(target.id, d).await?;
        st.audit(
            &c.user,
            "user_disable",
            None,
            Some(&target.login),
            json!({ "disabled": d }),
        )
        .await;
    }
    Ok(Json(st.db.user_by_id(target.id).await?))
}

/// Admins see every group; others see their own.
#[utoipa::path(
    get,
    path = "/api/v1/groups",
    tag = "groups",
    summary = "Groups: all for administrators, otherwise your own",
    responses((status = 200, body = Vec<Group>), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn list_groups(State(st): St, c: Caller) -> ApiResult<Json<Vec<Group>>> {
    if c.user.admin {
        Ok(Json(st.db.list_groups().await?))
    } else {
        Ok(Json(
            st.db
                .memberships(c.user.id)
                .await?
                .into_iter()
                .map(|m| m.group)
                .collect(),
        ))
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct NewGroup {
    name: String,
    #[serde(default)]
    description: String,
    level: PermissionLevel,
}

#[utoipa::path(
    post,
    path = "/api/v1/groups",
    tag = "groups",
    summary = "Add a group (administrators)",
    request_body = NewGroup,
    responses((status = 200, body = Group), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody))
)]
pub(crate) async fn create_group(
    State(st): St,
    c: Caller,
    Json(b): Json<NewGroup>,
) -> ApiResult<Json<Group>> {
    require_admin(&c.user)?;
    let g = st
        .db
        .create_group(&b.name, &b.description, b.level)
        .await
        .map_err(ApiError::bad)?;
    st.audit(
        &c.user,
        "group_create",
        None,
        Some(&g.name),
        json!({ "level": b.level }),
    )
    .await;
    Ok(Json(g))
}

/// Group owners manage members; only admins change the level.
pub(crate) async fn require_group_owner(st: &Server, u: &User, group: i64) -> ApiResult<()> {
    if u.admin || st.db.role(group, u.id).await? == Some(GroupRole::Owner) {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "only an owner of this group can do this",
        ))
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct GroupPatch {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    level: Option<PermissionLevel>,
}

#[utoipa::path(
    patch,
    path = "/api/v1/groups/{id}",
    tag = "groups",
    summary = "Rename a group or change its permission level",
    params(("id" = i64, Path, description = "Group id")),
    request_body = GroupPatch,
    responses((status = 200, body = Group), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn update_group(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<i64>,
    Json(b): Json<GroupPatch>,
) -> ApiResult<Json<Group>> {
    if b.level.is_some() {
        require_admin(&c.user)?;
    } else {
        require_group_owner(&st, &c.user, id).await?;
    }
    let g = st
        .db
        .update_group(id, b.name.as_deref(), b.description.as_deref(), b.level)
        .await?;
    st.audit(
        &c.user,
        "group_update",
        None,
        Some(&g.name),
        json!({ "name": b.name, "level": b.level }),
    )
    .await;
    Ok(Json(g))
}

#[utoipa::path(
    get,
    path = "/api/v1/groups/{id}/members",
    tag = "groups",
    summary = "A group's members and their roles",
    params(("id" = i64, Path, description = "Group id")),
    responses((status = 200, body = Vec<Member>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody))
)]
pub(crate) async fn group_members(
    State(st): St,
    c: Caller,
    UrlPath(id): UrlPath<i64>,
) -> ApiResult<Json<Vec<Member>>> {
    if !c.user.admin && st.db.role(id, c.user.id).await?.is_none() {
        return Err(ApiError::not_found(format!("group {id}")));
    }
    Ok(Json(st.db.members(id).await?))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SetRole {
    role: GroupRole,
}

#[utoipa::path(
    put,
    path = "/api/v1/groups/{id}/members/{login}",
    tag = "groups",
    summary = "Add someone to a group or change their role (group owners)",
    params(("id" = i64, Path, description = "Group id"), ("login" = String, Path, description = "The user's login")),
    request_body = SetRole,
    responses((status = 204, description = "Done"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn set_member(
    State(st): St,
    c: Caller,
    UrlPath((id, login)): UrlPath<(i64, String)>,
    Json(b): Json<SetRole>,
) -> ApiResult<StatusCode> {
    require_group_owner(&st, &c.user, id).await?;
    let g = st.db.group(id).await?;
    let u = st.db.user_by_login(&login).await?;
    st.db.set_member(id, u.id, b.role).await?;
    st.audit(
        &c.user,
        "member_set",
        None,
        Some(&g.name),
        json!({ "user": u.login, "role": b.role }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    delete,
    path = "/api/v1/groups/{id}/members/{login}",
    tag = "groups",
    summary = "Remove someone from a group (group owners)",
    params(("id" = i64, Path, description = "Group id"), ("login" = String, Path, description = "The user's login")),
    responses((status = 204, description = "Done"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn remove_member(
    State(st): St,
    c: Caller,
    UrlPath((id, login)): UrlPath<(i64, String)>,
) -> ApiResult<StatusCode> {
    require_group_owner(&st, &c.user, id).await?;
    let g = st.db.group(id).await?;
    let u = st.db.user_by_login(&login).await?;
    st.db.remove_member(id, u.id).await?;
    st.audit(
        &c.user,
        "member_remove",
        None,
        Some(&g.name),
        json!({ "user": u.login }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

// ---- projects ----

/// A project as the server lists it: the project, where it sits, and what
/// the caller may do in it.
#[derive(Serialize, Deserialize, utoipa::ToSchema)]
pub struct ServerProject {
    #[serde(flatten)]
    pub info: ProjectInfo,
    pub group: Group,
    pub owner: String,
    pub access: Access,
    /// When a personal project will be deleted unless someone uses it
    /// before then (`[limits] idle_days`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// People who asked for access and wait for an answer, for those who
    /// may give one.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub requests: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// `asked`: the requests for access each project has open.
async fn server_project(
    st: &Server,
    c: &User,
    row: &ProjectRow,
    asked: &HashMap<String, usize>,
) -> ApiResult<Option<ServerProject>> {
    let access = st.access(c, row).await?;
    if !access.allows(Action::View) {
        return Ok(None);
    }
    let h = st.handle(row, &c.login).await?;
    let info = h
        .store
        .list_projects()
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::internal("empty project file"))?;
    Ok(Some(ServerProject {
        info: ProjectInfo {
            id: row.uuid.clone(),
            ..info
        },
        group: row.group.clone(),
        owner: row.owner.clone(),
        requests: if access.allows(Action::Manage) {
            asked.get(&row.uuid).copied().unwrap_or(0)
        } else {
            0
        },
        access,
        expires_at: st.expires_at(row).await,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects",
    tag = "projects",
    summary = "Projects you may see, with your access to each",
    responses((status = 200, body = Vec<ServerProject>), (status = 401, description = "Not signed in", body = ErrorBody))
)]
pub(crate) async fn list_projects(State(st): St, c: Caller) -> ApiResult<Json<Vec<ServerProject>>> {
    let mut out = Vec::new();
    let asked = st.db.access_requests().await?;
    for row in st.db.projects().await? {
        if let Some(p) = server_project(&st, &c.user, &row, &asked).await? {
            out.push(p);
        }
    }
    Ok(Json(out))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct NewProject {
    name: String,
    #[serde(default)]
    description: String,
    /// Group name. Optional when the caller is in exactly one group.
    #[serde(default)]
    group: Option<String>,
    /// The project's id, a lower-case UUID no project has yet, so that a
    /// project made again elsewhere keeps its links (administrators only).
    /// Left out: a new one.
    #[serde(default)]
    id: Option<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects",
    tag = "projects",
    summary = "Make a project in one of your groups",
    request_body = NewProject,
    responses((status = 200, body = ServerProject), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 409, description = "A project has that id already", body = ErrorBody))
)]
pub(crate) async fn create_project(
    State(st): St,
    c: Caller,
    Json(b): Json<NewProject>,
) -> ApiResult<Json<ServerProject>> {
    if b.name.trim().is_empty() {
        return Err(ApiError::bad("a project needs a name"));
    }
    if let Some(id) = &b.id {
        if !c.user.admin {
            return Err(ApiError::forbidden(
                "only an administrator may choose a project's id",
            ));
        }
        if !patina_project::is_project_id(id) {
            return Err(ApiError::bad(format!(
                "{id:?} is not a project id: use a lower-case UUID"
            )));
        }
        if st.db.project(id).await?.is_some() {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                format!("there is already a project {id}"),
            ));
        }
    }
    let limit = st.cfg.limits.max_projects_per_user;
    if limit > 0 && !c.user.admin && st.db.owned_projects(c.user.id).await? >= limit {
        return Err(ApiError::forbidden(format!(
            "This server keeps at most {limit} projects per person; delete one to make another"
        )));
    }
    let personal = st.ensure_personal_group(&c.user).await?;
    let memberships = st.db.memberships(c.user.id).await?;
    let group = match &b.group {
        Some(name) => {
            let g = st.db.group_by_name(name).await?;
            if !c.user.admin && !memberships.iter().any(|m| m.group.id == g.id) {
                return Err(ApiError::forbidden(format!(
                    "you are not a member of {name}"
                )));
            }
            g
        }
        None if personal.is_some() => personal.clone().expect("checked"),
        None => match memberships.as_slice() {
            [m] => m.group.clone(),
            [] if c.user.admin => admins_group(&st, &c.user).await?,
            [] => {
                return Err(ApiError::forbidden(
                    "you are not in any group yet; ask an administrator",
                ));
            }
            _ => return Err(ApiError::bad("you are in several groups: say which one")),
        },
    };
    let made = st
        .contents
        .create(
            b.id.as_deref(),
            b.name.trim(),
            &b.description,
            &c.user.login,
        )
        .await?;
    let uuid = made.id;
    st.db
        .add_project(&uuid, group.id, c.user.id, &made.place)
        .await?;
    st.audit(
        &c.user,
        "project_create",
        Some(&uuid),
        Some(b.name.trim()),
        json!({ "group": group.name }),
    )
    .await;
    let row = st
        .db
        .project(&uuid)
        .await?
        .ok_or_else(|| ApiError::internal("project vanished"))?;
    let p = server_project(&st, &c.user, &row, &st.db.access_requests().await?)
        .await?
        .ok_or_else(|| ApiError::internal("cannot see own project"))?;
    Ok(Json(p))
}

/// Where an administrator in no group puts a new project: the server's
/// only group, or, on a server with none yet (a fresh one), a private
/// group of their own named after their login, which they own.
async fn admins_group(st: &Server, admin: &User) -> ApiResult<Group> {
    // Someone's personal group is never the administrator's default.
    let mut groups = Vec::new();
    for g in st.db.list_groups().await? {
        if !st.db.is_personal_group(g.id).await.unwrap_or(false) {
            groups.push(g);
        }
    }
    match groups.as_slice() {
        [g] => Ok(g.clone()),
        [] => {
            let g = st
                .db
                .create_group(
                    &admin.login,
                    "Made for the first project",
                    PermissionLevel::Private,
                )
                .await
                .map_err(ApiError::bad)?;
            st.db.set_member(g.id, admin.id, GroupRole::Owner).await?;
            st.audit(
                admin,
                "group_create",
                None,
                Some(&g.name),
                json!({ "level": g.level, "for": "first project" }),
            )
            .await;
            Ok(g)
        }
        gs => Err(ApiError::bad(format!(
            "say which group: {}",
            gs.iter()
                .map(|g| g.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}",
    tag = "projects",
    summary = "One project",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = ServerProject), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_project(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<ServerProject>> {
    let (row, ..) = st.visible(&c.user, &p).await?;
    let sp = server_project(&st, &c.user, &row, &st.db.access_requests().await?)
        .await?
        .ok_or_else(|| ApiError::not_found(&p))?;
    Ok(Json(sp))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/access",
    tag = "projects",
    summary = "What you may do in a project, and why",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Access), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_access(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Access>> {
    let (_, access, _) = st.visible(&c.user, &p).await?;
    Ok(Json(access))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct ProjectPatch {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    /// Move the project to another group (needs the Manage right there and
    /// membership of the new group).
    #[serde(default)]
    group: Option<String>,
}

#[utoipa::path(
    patch,
    path = "/api/v1/projects/{p}",
    tag = "projects",
    summary = "Rename a project, change its description or move it to another group",
    params(("p" = String, Path, description = "Project id")),
    request_body = ProjectPatch,
    responses((status = 200, body = ServerProject), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn update_project(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<ProjectPatch>,
) -> ApiResult<Json<ServerProject>> {
    if let Some(gname) = &b.group {
        let (_, access, _) = st.visible(&c.user, &p).await?;
        access.check(Action::Manage).map_err(ApiError::forbidden)?;
        let g = st.db.group_by_name(gname).await?;
        if !c.user.admin && st.db.role(g.id, c.user.id).await?.is_none() {
            return Err(ApiError::forbidden(format!(
                "you are not a member of {gname}"
            )));
        }
        st.db.move_project(&p, g.id).await?;
        st.audit(
            &c.user,
            "project_move",
            Some(&p),
            None,
            json!({ "group": g.name }),
        )
        .await;
    }
    if b.name.is_some() || b.description.is_some() {
        let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
        h.store
            .update_project(&h.id, b.name.clone(), b.description.clone())
            .await?;
        st.audit(
            &c.user,
            "project_update",
            Some(&p),
            None,
            json!({ "name": b.name }),
        )
        .await;
    }
    let (row, ..) = st.visible(&c.user, &p).await?;
    let sp = server_project(&st, &c.user, &row, &st.db.access_requests().await?)
        .await?
        .ok_or_else(|| ApiError::not_found(&p))?;
    Ok(Json(sp))
}

/// Deleting moves the project file to `trash/` in the data folder.
#[utoipa::path(
    delete,
    path = "/api/v1/projects/{p}",
    tag = "projects",
    summary = "Delete a project (it moves to the server's trash)",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 204, description = "Deleted"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn delete_project(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<StatusCode> {
    let (row, access, _) = st.visible(&c.user, &p).await?;
    access.check(Action::Manage).map_err(ApiError::forbidden)?;
    st.trash_project(&row).await?;
    st.audit(
        &c.user,
        "project_delete",
        Some(&p),
        None,
        json!({ "file": row.file }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

// ---- slides ----

/// Point a slide at its URL on this server (its image's, when linked);
/// the file path stays private.
async fn public_slide(st: &Server, project: &str, mut s: Slide) -> Slide {
    s.uri = match st.db.image_of(project, &s.id).await {
        Ok(Some(image)) => image_url(&image),
        _ => slide_url(project, &s.id),
    };
    s
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides",
    tag = "slides",
    summary = "A project's slides",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Vec<SlideRef>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list_slides(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Vec<SlideRef>>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let mut v = h.store.list_slides(&p_id(&h)).await?;
    let links = st.db.image_links(&p).await?;
    for s in &mut v {
        s.uri = st.client_slide_url(&links, &p, &s.id);
    }
    Ok(Json(v))
}

pub(crate) fn p_id(h: &Handle) -> String {
    h.id.clone()
}

/// Every slide's full record, in name order: what `POST .../slides/query`
/// answers with no filter. A read-only copy of the server (`publish-static`)
/// keeps this one answer, and clients filter it themselves there.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/query",
    tag = "slides",
    summary = "Every slide's full record, in name order (the query with no filter)",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Vec<Slide>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn all_slides(
    st: St,
    c: Caller,
    p: UrlPath<String>,
) -> ApiResult<Json<Vec<Slide>>> {
    query_slides(st, c, p, Json(SlideQuery::default())).await
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/slides/query",
    tag = "slides",
    summary = "Find slides by tag, dataset, case and key-values, in order",
    params(("p" = String, Path, description = "Project id")),
    request_body = SlideQuery,
    responses((status = 200, body = Vec<Slide>), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn query_slides(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(q): Json<SlideQuery>,
) -> ApiResult<Json<Vec<Slide>>> {
    let (_, access, h) = st.visible(&c.user, &p).await?;
    let mut v = h.store.query_slides(&p_id(&h), &q).await?;
    st.uncounted(&c.user, &access, &p, &mut v).await?;
    let links = st.db.image_links(&p).await?;
    Ok(Json(
        v.into_iter()
            .map(|mut s| {
                s.uri = st.client_slide_url(&links, &p, &s.id);
                s
            })
            .collect(),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}",
    tag = "slides",
    summary = "One slide with its details, tags and metadata",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 200, body = Slide), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_slide(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> ApiResult<Json<Slide>> {
    let (_, access, h) = st.visible(&c.user, &p).await?;
    let mut slide = [h.store.get_slide(&p_id(&h), &s).await?];
    st.uncounted(&c.user, &access, &p, &mut slide).await?;
    let [slide] = slide;
    Ok(Json(public_slide(&st, &p, slide).await))
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
pub(crate) struct Created {
    id: String,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/slides",
    tag = "slides",
    summary = "Add a slide from the server's slide folders",
    params(("p" = String, Path, description = "Project id")),
    request_body = NewSlide,
    responses((status = 200, body = Created), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn add_slide(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(mut b): Json<NewSlide>,
) -> ApiResult<Json<Created>> {
    st.check_slide_path(&c.user, &b.uri)?;
    // Open it now, so a project never holds a slide the server cannot read,
    // and fill in what the file knows; a file another project already uses
    // is known from its image.
    let info = st
        .info_for(&c.user, &b.uri)
        .await
        .map_err(|e| ApiError::bad(format!("cannot open {}: {e}", b.uri)))?;
    if b.pixel_size.is_none() {
        b.pixel_size = info.microns_per_pixel.map(|m| [m, m]);
    }
    if b.channel_names.is_empty() {
        b.channel_names = crate::steps::channel_names(&info.channels);
    }
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let id = h.store.add_slide(&p_id(&h), b.clone()).await?;
    st.db
        .link_images(&p, &[(id.clone(), b.uri.clone())])
        .await?;
    st.audit(
        &c.user,
        "slide_add",
        Some(&p),
        Some(&id),
        json!({ "name": b.name, "path": b.uri }),
    )
    .await;
    // A public dataset's streamed slide, added without asking for a check,
    // is marked as released by its publisher; anything else is checked for
    // PHI in the background (docs/phi.md).
    if let Some(ds) = patina_core::setup::marks_public(&b) {
        st.mark_public_source(&c.user, &p, std::slice::from_ref(&id), ds)
            .await;
    } else if st.check_phi_on_add() && st.db.phi(&p, &id).await.is_ok_and(|s| s == "unknown") {
        st.start_phi_check(&c.user, &p, vec![(id.clone(), b.uri.clone())])
            .await;
    }
    Ok(Json(Created { id }))
}

#[utoipa::path(
    patch,
    path = "/api/v1/projects/{p}/slides/{s}",
    tag = "slides",
    summary = "Change a slide's name, description, pixel size or channel names",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    request_body = SlideUpdate,
    responses((status = 200, body = Slide), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn update_slide(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
    Json(b): Json<SlideUpdate>,
) -> ApiResult<Json<Slide>> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let out = h.store.update_slide(&p_id(&h), &s, b.clone()).await?;
    st.audit(
        &c.user,
        "slide_update",
        Some(&p),
        Some(&s),
        serde_json::to_value(&b).unwrap_or_default(),
    )
    .await;
    Ok(Json(public_slide(&st, &p, out).await))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Slides {
    slides: Vec<String>,
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
pub(crate) struct Count {
    count: usize,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/slides/remove",
    tag = "slides",
    summary = "Remove slides from a project (they go to the trash)",
    params(("p" = String, Path, description = "Project id")),
    request_body = Slides,
    responses((status = 200, body = Count), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn remove_slides(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<Slides>,
) -> ApiResult<Json<Count>> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let count = h.store.remove_slides(&p_id(&h), &b.slides).await?;
    st.sync_images(&p, &h).await?;
    st.audit(
        &c.user,
        "slide_remove",
        Some(&p),
        None,
        json!({ "slides": b.slides }),
    )
    .await;
    Ok(Json(Count { count }))
}

// ---- datasets ----

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/datasets",
    tag = "datasets",
    summary = "A project's datasets",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Vec<Dataset>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list_datasets(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Vec<Dataset>>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    Ok(Json(h.store.list_datasets(&p_id(&h)).await?))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct NameDesc {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/datasets",
    tag = "datasets",
    summary = "Make a dataset",
    params(("p" = String, Path, description = "Project id")),
    request_body = NameDesc,
    responses((status = 200, body = Dataset), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn create_dataset(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<NameDesc>,
) -> ApiResult<Json<Dataset>> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let name = b.name.unwrap_or_default();
    let d = h
        .store
        .create_dataset(&p_id(&h), &name, b.description.as_deref().unwrap_or(""))
        .await?;
    st.audit(
        &c.user,
        "dataset_create",
        Some(&p),
        Some(&d.id),
        json!({ "name": name }),
    )
    .await;
    Ok(Json(d))
}

#[utoipa::path(
    patch,
    path = "/api/v1/projects/{p}/datasets/{d}",
    tag = "datasets",
    summary = "Rename a dataset or change its description",
    params(("p" = String, Path, description = "Project id"), ("d" = String, Path, description = "Dataset id")),
    request_body = NameDesc,
    responses((status = 200, body = Dataset), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn update_dataset(
    State(st): St,
    c: Caller,
    UrlPath((p, d)): UrlPath<(String, String)>,
    Json(b): Json<NameDesc>,
) -> ApiResult<Json<Dataset>> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let out = h
        .store
        .update_dataset(&p_id(&h), &d, b.name.clone(), b.description)
        .await?;
    st.audit(
        &c.user,
        "dataset_update",
        Some(&p),
        Some(&d),
        json!({ "name": b.name }),
    )
    .await;
    Ok(Json(out))
}

#[utoipa::path(
    delete,
    path = "/api/v1/projects/{p}/datasets/{d}",
    tag = "datasets",
    summary = "Delete a dataset (its slides stay in the project)",
    params(("p" = String, Path, description = "Project id"), ("d" = String, Path, description = "Dataset id")),
    responses((status = 204, description = "Done"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn delete_dataset(
    State(st): St,
    c: Caller,
    UrlPath((p, d)): UrlPath<(String, String)>,
) -> ApiResult<StatusCode> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    h.store.delete_dataset(&p_id(&h), &d).await?;
    st.audit(&c.user, "dataset_delete", Some(&p), Some(&d), json!({}))
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/datasets/{d}/link",
    tag = "datasets",
    summary = "Put slides in a dataset",
    params(("p" = String, Path, description = "Project id"), ("d" = String, Path, description = "Dataset id")),
    request_body = Slides,
    responses((status = 200, body = Count), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn link_slides(
    State(st): St,
    c: Caller,
    UrlPath((p, d)): UrlPath<(String, String)>,
    Json(b): Json<Slides>,
) -> ApiResult<Json<Count>> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let count = h.store.link_slides(&p_id(&h), &d, &b.slides).await?;
    st.audit(
        &c.user,
        "dataset_link",
        Some(&p),
        Some(&d),
        json!({ "slides": b.slides }),
    )
    .await;
    Ok(Json(Count { count }))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/datasets/{d}/unlink",
    tag = "datasets",
    summary = "Take slides out of a dataset",
    params(("p" = String, Path, description = "Project id"), ("d" = String, Path, description = "Dataset id")),
    request_body = Slides,
    responses((status = 200, body = Count), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn unlink_slides(
    State(st): St,
    c: Caller,
    UrlPath((p, d)): UrlPath<(String, String)>,
    Json(b): Json<Slides>,
) -> ApiResult<Json<Count>> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let count = h.store.unlink_slides(&p_id(&h), &d, &b.slides).await?;
    st.audit(
        &c.user,
        "dataset_unlink",
        Some(&p),
        Some(&d),
        json!({ "slides": b.slides }),
    )
    .await;
    Ok(Json(Count { count }))
}

// ---- registering a set of slides (a study's cases) ----

use patina_core::phi_standing::PhiStanding;
pub use patina_core::setup::{
    CASE_KEY, PHI_STATES, PhiStatus, REGISTER_MAX, RegisterRequest, RegisterResult, Registered,
};

/// Add a set of server files to a project in one call
/// ([`patina_core::setup::register`], which the desktop app runs for local
/// projects too): each is opened first (as `POST .../slides` does), files
/// already in the project are reused rather than added twice, and every
/// slide gets its case, its key-values, the tags and the dataset. One file
/// that cannot be opened does not stop the others; it is reported with its
/// error.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/slides/register",
    tag = "slides",
    summary = "Add many slide files at once, with their case, key-values, tags and dataset",
    params(("p" = String, Path, description = "Project id")),
    request_body = RegisterRequest,
    responses((status = 200, body = RegisterResult), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn register_slides(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<RegisterRequest>,
) -> ApiResult<Json<RegisterResult>> {
    // Run to the end even if the client stops waiting: opening streamed
    // slides takes a while, and a registration cut off halfway would leave
    // slides without their key-values, dataset or PHI check.
    let user = c.user;
    tokio::spawn(register_slides_all(st, user, p, b, false))
        .await
        .map_err(ApiError::internal)?
}

/// Register `b`'s slides in project `p` as `user`. `from_catalog`: the
/// paths come from this server's own catalog (`crate::catalog`), so they
/// need not be in its slide folders.
pub(crate) async fn register_slides_all(
    st: Arc<Server>,
    user: User,
    p: String,
    b: RegisterRequest,
    from_catalog: bool,
) -> ApiResult<Json<RegisterResult>> {
    patina_core::setup::check_request(&b).map_err(|e| ApiError::bad(e.to_string()))?;
    let (h, _g, access) = st.writable(&user, &p, Action::Organise).await?;
    access
        .check(Action::Annotate)
        .map_err(ApiError::forbidden)?;
    let pid = p_id(&h);
    let r = patina_core::setup::register(&*h.store, &pid, &b, |e| {
        let (st, user) = (st.clone(), user.clone());
        async move {
            let path = e.path.trim().to_owned();
            if !from_catalog {
                st.check_slide_path(&user, &path).map_err(|e| e.message)?;
            }
            let info = st
                .info_for(&user, &path)
                .await
                .map_err(|err| format!("cannot open {path}: {err}"))?;
            Ok(NewSlide {
                uri: path,
                pixel_size: info.microns_per_pixel.map(|m| [m, m]),
                channel_names: crate::steps::channel_names(&info.channels),
                ..Default::default()
            })
        }
    })
    .await?;
    let added: Vec<(String, String)> = r
        .slides
        .iter()
        .filter_map(|s| Some((s.id.clone()?, s.path.trim().to_owned())))
        .collect();
    st.db.link_images(&p, &added).await?;
    if r.dataset_created
        && let Some(d) = &r.dataset
    {
        st.audit(
            &user,
            "dataset_create",
            Some(&p),
            Some(&d.id),
            json!({ "name": d.name }),
        )
        .await;
    }

    // A public dataset's slides, added without asking for a check, are
    // marked as released by their publisher.
    let public: Vec<String> = r
        .slides
        .iter()
        .filter(|s| s.public_source)
        .filter_map(|s| s.id.clone())
        .collect();
    if let Some(ds) = patina_core::setup::public_dataset(&b)
        && !public.is_empty()
    {
        st.mark_public_source(&user, &p, &public, ds).await;
    }
    // Slides never checked are checked for PHI in one background job
    // (docs/phi.md), new or already in the project. A file whose image
    // another project already had checked keeps that image's status.
    let mut new: Vec<(String, String)> = Vec::new();
    for s in r.slides.iter().filter(|s| !s.public_source) {
        if let Some(id) = &s.id
            && st.db.phi(&p, id).await.is_ok_and(|s| s == "unknown")
        {
            new.push((id.clone(), s.path.trim().to_owned()));
        }
    }
    if !new.is_empty() && st.check_phi_on_add() {
        st.start_phi_check(&user, &p, new).await;
    }
    st.audit(
        &user,
        "slides_register",
        Some(&p),
        None,
        json!({
            "added": r.slides.iter().filter(|s| s.id.is_some() && !s.existing)
                .map(|s| json!({ "id": s.id, "path": s.path, "case": s.case })).collect::<Vec<_>>(),
            "existing": r.existing,
            "failed": r.failed,
            "dataset": r.dataset.as_ref().map(|d| &d.id),
            "tags": r.tags,
        }),
    )
    .await;
    Ok(Json(r))
}

// ---- PHI status ----

/// Every slide in the project with its PHI status.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/phi",
    tag = "phi",
    summary = "Every slide's PHI status",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Vec<PhiStatus>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list_phi(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Vec<PhiStatus>>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let mut flags = st.db.phi_states(&p).await?;
    let all = patina_core::project::SlideQuery::default();
    let slides = h.store.query_slides(&p_id(&h), &all).await?;
    Ok(Json(
        slides
            .into_iter()
            .map(|s| {
                let (phi, set_by, set_at) = flags
                    .remove(&s.id)
                    .unwrap_or_else(|| ("unknown".to_owned(), None, None));
                let standing = PhiStanding::of(&s, Some(&phi));
                PhiStatus {
                    found: match standing {
                        PhiStanding::Flagged => patina_core::review_sheet::found(&s),
                        _ => Vec::new(),
                    },
                    standing: Some(standing),
                    slide: s.id,
                    name: s.name,
                    phi,
                    set_by,
                    set_at,
                }
            })
            .collect(),
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SetPhi {
    slides: Vec<String>,
    state: String,
    #[serde(default)]
    reason: String,
}

/// Set slides' PHI status. Tightening is open, loosening is not
/// (docs/reference/phi-checks.md): anyone who may annotate can mark a
/// slide `flagged` or `contains_phi`; moving one back to `unknown` (to be
/// checked again) needs the right to organise the project. `no_findings`
/// comes only from the automated PHI check (`crate::phi`) and
/// `deidentified` only from a certifier (Phase 10b), so both are refused
/// here.
#[utoipa::path(
    put,
    path = "/api/v1/projects/{p}/phi",
    tag = "phi",
    summary = "Set slides' PHI status by hand",
    params(("p" = String, Path, description = "Project id")),
    request_body = SetPhi,
    responses((status = 200, body = Count), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn set_phi(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    headers: axum::http::HeaderMap,
    Json(b): Json<SetPhi>,
) -> ApiResult<Json<Count>> {
    let state = b.state.trim();
    let mut need = patina_core::setup::phi_by_hand(state).map_err(|m| {
        if PHI_STATES.contains(&state) {
            ApiError::forbidden(m)
        } else {
            ApiError::bad(m)
        }
    })?;
    if b.slides.is_empty() {
        return Err(ApiError::bad("no slides"));
    }
    // contains_phi back to flagged loosens a person's decision: it needs
    // the same right as unknown, and an agent may not do it at all.
    let mut looser = None;
    for s in &b.slides {
        if let Ok(from) = st.db.phi(&p, s).await
            && patina_core::setup::phi_loosens(&from, state)
        {
            looser = Some(s);
            need = Action::Organise;
            break;
        }
    }
    let (h, _g, _) = st.writable(&c.user, &p, need).await?;
    if let Some(s) = looser
        && headers.contains_key(AGENT_HEADER)
    {
        return Err(ApiError::forbidden(
            patina_core::setup::phi_by_agent_from(s, "contains_phi", state).unwrap_err(),
        ));
    }
    let ids: std::collections::HashSet<String> = h
        .store
        .list_slides(&p_id(&h))
        .await?
        .into_iter()
        .map(|s| s.id)
        .collect();
    if let Some(missing) = b.slides.iter().find(|s| !ids.contains(*s)) {
        return Err(ApiError::not_found(format!("slide {missing}")));
    }
    // A slide's status is its image's, shared by every project using the
    // file. Tightening it is open to anyone who may here; putting it back
    // to unknown needs the right to organise every project using it.
    if state == "unknown" && !c.user.admin {
        for s in &b.slides {
            let Some(image) = st.db.image_of(&p, s).await? else {
                continue;
            };
            for (q, _) in st.db.image_users(&image).await? {
                let may = match st.db.project(&q).await? {
                    Some(row) => st.access(&c.user, &row).await?.allows(Action::Organise),
                    None => false,
                };
                if !may {
                    return Err(ApiError::forbidden(format!(
                        "slide {s} is also used in a project you cannot organise, \
                         so only a server administrator can put its PHI status back to unknown"
                    )));
                }
            }
        }
    }
    let old = st.db.set_phi(&p, &b.slides, state, &c.user.login).await?;
    for (s, was) in b.slides.iter().zip(&old) {
        st.audit(
            &c.user,
            "phi_set",
            Some(&p),
            Some(s),
            json!({ "from": was, "to": state, "reason": b.reason }),
        )
        .await;
    }
    Ok(Json(Count {
        count: b.slides.len(),
    }))
}

// ---- tags and key-values (annotations in OMERO's sense) ----

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/tags",
    tag = "tags",
    summary = "A project's tags",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Vec<Tag>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list_tags(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Vec<Tag>>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    Ok(Json(h.store.list_tags(&p_id(&h)).await?))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct TagPatch {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    /// Absent: unchanged. `null`: no colour.
    #[serde(default, with = "double_option")]
    colour: Option<Option<String>>,
}

mod double_option {
    use serde::{Deserialize, Deserializer};
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Option<String>>, D::Error> {
        Ok(Some(Option::deserialize(d)?))
    }
}

/// Renaming, recolouring and deleting tags changes the project's
/// vocabulary for everyone, so it needs the Organise right.
#[utoipa::path(
    patch,
    path = "/api/v1/projects/{p}/tags/{tag}",
    tag = "tags",
    summary = "Rename or recolour a tag",
    params(("p" = String, Path, description = "Project id"), ("tag" = String, Path, description = "Tag id")),
    request_body = TagPatch,
    responses((status = 200, body = Tag), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn update_tag(
    State(st): St,
    c: Caller,
    UrlPath((p, tag)): UrlPath<(String, String)>,
    Json(b): Json<TagPatch>,
) -> ApiResult<Json<Tag>> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let t = h
        .store
        .update_tag(&p_id(&h), &tag, b.name.clone(), b.description, b.colour)
        .await?;
    st.audit(
        &c.user,
        "tag_update",
        Some(&p),
        Some(&tag),
        json!({ "name": b.name }),
    )
    .await;
    Ok(Json(t))
}

#[utoipa::path(
    delete,
    path = "/api/v1/projects/{p}/tags/{tag}",
    tag = "tags",
    summary = "Delete a tag from every slide",
    params(("p" = String, Path, description = "Project id"), ("tag" = String, Path, description = "Tag id")),
    responses((status = 204, description = "Done"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn delete_tag(
    State(st): St,
    c: Caller,
    UrlPath((p, tag)): UrlPath<(String, String)>,
) -> ApiResult<StatusCode> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    h.store.delete_tag(&p_id(&h), &tag).await?;
    st.audit(&c.user, "tag_delete", Some(&p), Some(&tag), json!({}))
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct TagSlides {
    slides: Vec<String>,
    #[serde(default)]
    add: Vec<String>,
    #[serde(default)]
    remove: Vec<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/tags/apply",
    tag = "tags",
    summary = "Add and remove tags on slides (new tag names are created)",
    params(("p" = String, Path, description = "Project id")),
    request_body = TagSlides,
    responses((status = 204, description = "Done"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn tag_slides(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<TagSlides>,
) -> ApiResult<StatusCode> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    h.store
        .tag_slides(&p_id(&h), &b.slides, &b.add, &b.remove)
        .await?;
    st.audit(
        &c.user,
        "tag_slides",
        Some(&p),
        None,
        json!({ "slides": b.slides, "add": b.add, "remove": b.remove }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SetMetadata {
    slides: Vec<String>,
    source: String,
    pairs: Vec<(String, String)>,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/metadata/set",
    tag = "metadata",
    summary = "Set key-values on slides",
    params(("p" = String, Path, description = "Project id")),
    request_body = SetMetadata,
    responses((status = 204, description = "Done"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn set_metadata(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    headers: axum::http::HeaderMap,
    Json(b): Json<SetMetadata>,
) -> ApiResult<StatusCode> {
    not_by_agent(&headers, patina_core::mapping_draft::reserved(&b.source))?;
    not_data_tags(crate::governance::reserved(&b.source))?;
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    if review_source(&b.source) {
        let pairs: Vec<_> = b.pairs.iter().map(|(k, v)| (&**k, Some(&**v))).collect();
        not_review_records(&h, &c.user, &headers, &b.slides, &pairs).await?;
    }
    h.store
        .set_metadata(&p_id(&h), &b.slides, &b.source, &b.pairs)
        .await?;
    st.audit(
        &c.user,
        "metadata_set",
        Some(&p),
        None,
        json!({ "slides": b.slides, "source": b.source, "keys": b.pairs.iter().map(|p| &p.0).collect::<Vec<_>>() }),
    ).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Clean channel names are a person's to approve, so an agent cannot write
/// or remove them as plain key-value pairs.
fn not_by_agent(headers: &axum::http::HeaderMap, names: bool) -> ApiResult<()> {
    if names && headers.contains_key(AGENT_HEADER) {
        return Err(ApiError::bad(
            "clean channel names are drafted with mapping.draft and approved by a person",
        ));
    }
    Ok(())
}

fn review_source(source: &str) -> bool {
    source.eq_ignore_ascii_case(patina_core::review::SOURCE)
}

/// Who signed what in a PHI review changes through the review's own calls
/// ([`patina_core::review_sheet::plain_change`]).
async fn not_review_records(
    h: &Handle,
    user: &User,
    headers: &axum::http::HeaderMap,
    slides: &[String],
    changes: &[(&str, Option<&str>)],
) -> ApiResult<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let by_agent = headers.contains_key(AGENT_HEADER);
    for id in slides {
        let s = h.store.get_slide(&p_id(h), id).await?;
        for (key, value) in changes {
            patina_core::review_sheet::plain_change(&s, key, *value, &user.login, by_agent)
                .map_err(ApiError::bad)?;
        }
    }
    Ok(())
}

/// Data tags have rules of their own on who may change them.
fn not_data_tags(tags: bool) -> ApiResult<()> {
    if tags {
        return Err(ApiError::bad(
            "data tags are changed with PUT /api/v1/projects/{p}/data-tags, not as key-value pairs",
        ));
    }
    Ok(())
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct RemoveMetadata {
    slides: Vec<String>,
    #[serde(default)]
    source: Option<String>,
    keys: Vec<String>,
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/metadata/remove",
    tag = "metadata",
    summary = "Remove keys from slides",
    params(("p" = String, Path, description = "Project id")),
    request_body = RemoveMetadata,
    responses((status = 200, body = Count), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn remove_metadata(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    headers: axum::http::HeaderMap,
    Json(b): Json<RemoveMetadata>,
) -> ApiResult<Json<Count>> {
    let names = b
        .keys
        .iter()
        .any(|k| patina_core::mapping_draft::reserved_key(k));
    not_by_agent(&headers, names)?;
    not_data_tags(b.keys.iter().any(|k| crate::governance::reserved_key(k)))?;
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    if b.source.as_deref().is_none_or(review_source) {
        // With no source named, a key goes from every source it is under.
        let ours = |k: &&String| b.source.is_some() || k.to_lowercase().starts_with("review.");
        let keys: Vec<_> = b.keys.iter().filter(ours).map(|k| (&**k, None)).collect();
        not_review_records(&h, &c.user, &headers, &b.slides, &keys).await?;
    }
    let count = h
        .store
        .remove_metadata(&p_id(&h), &b.slides, b.source.as_deref(), &b.keys)
        .await?;
    st.audit(
        &c.user,
        "metadata_remove",
        Some(&p),
        None,
        json!({ "slides": b.slides, "keys": b.keys }),
    )
    .await;
    Ok(Json(Count { count }))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct ReplaceSource {
    rows: Vec<(String, Vec<(String, String)>)>,
}

/// Replacing a whole source (a CSV re-import) can remove other people's
/// values, so it needs the Organise right.
#[utoipa::path(
    put,
    path = "/api/v1/projects/{p}/metadata/sources/{source}",
    tag = "metadata",
    summary = "Replace every key-value from one source (a CSV re-import)",
    params(("p" = String, Path, description = "Project id"), ("source" = String, Path, description = "Key-value source, such as user or catalog:<id>")),
    request_body = ReplaceSource,
    responses((status = 204, description = "Done"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn replace_metadata_source(
    State(st): St,
    c: Caller,
    UrlPath((p, source)): UrlPath<(String, String)>,
    Json(b): Json<ReplaceSource>,
) -> ApiResult<StatusCode> {
    not_data_tags(crate::governance::reserved(&source))?;
    if review_source(&source) {
        return Err(ApiError::bad(
            "a slide's PHI review is not replaced as key-value pairs",
        ));
    }
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    h.store
        .replace_metadata_source(&p_id(&h), &source, &b.rows)
        .await?;
    st.audit(
        &c.user,
        "metadata_import",
        Some(&p),
        Some(&source),
        json!({ "rows": b.rows.len() }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

// ---- patient and sample data ----

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/clinical",
    tag = "clinical",
    summary = "A project's tables of patients and samples",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Vec<Table>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list_clinical(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Vec<Table>>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    Ok(Json(h.store.list_clinical(&p_id(&h)).await?))
}

/// A table holds many people's records at once, so it needs the Organise
/// right.
#[utoipa::path(
    put,
    path = "/api/v1/projects/{p}/clinical/{id}",
    tag = "clinical",
    summary = "Add a table of patients or samples, or replace the one with this id",
    params(("p" = String, Path, description = "Project id"), ("id" = String, Path, description = "Table id")),
    request_body = Table,
    responses((status = 200, body = Table), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn save_clinical(
    State(st): St,
    c: Caller,
    UrlPath((p, id)): UrlPath<(String, String)>,
    Json(t): Json<Table>,
) -> ApiResult<Json<Table>> {
    if t.id != id {
        return Err(ApiError::bad("the table has another id"));
    }
    t.check().map_err(ApiError::bad)?;
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let stored = h.store.save_clinical(&p_id(&h), &t).await?;
    st.audit(
        &c.user,
        "clinical_save",
        Some(&p),
        Some(&id),
        json!({ "rows": stored.rows.len(), "columns": stored.columns.len() }),
    )
    .await;
    Ok(Json(stored))
}

#[utoipa::path(
    delete,
    path = "/api/v1/projects/{p}/clinical/{id}",
    tag = "clinical",
    summary = "Remove a table of patients or samples",
    params(("p" = String, Path, description = "Project id"), ("id" = String, Path, description = "Table id")),
    responses((status = 204, description = "Done"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn delete_clinical(
    State(st): St,
    c: Caller,
    UrlPath((p, id)): UrlPath<(String, String)>,
) -> ApiResult<StatusCode> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    h.store.delete_clinical(&p_id(&h), &id).await?;
    st.audit(&c.user, "clinical_remove", Some(&p), Some(&id), Value::Null)
        .await;
    Ok(StatusCode::NO_CONTENT)
}

// ---- display settings, thumbnails, trash, relink ----

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/display",
    tag = "slides",
    summary = "A slide's saved display settings (null when none)",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 200, body = Option<DisplaySettings>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn load_display(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> ApiResult<Json<Option<DisplaySettings>>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    Ok(Json(h.store.load_display(&p_id(&h), &s).await?))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SaveDisplay {
    slides: Vec<String>,
    settings: Option<DisplaySettings>,
}

#[utoipa::path(
    put,
    path = "/api/v1/projects/{p}/display",
    tag = "slides",
    summary = "Save display settings for slides (null clears them)",
    params(("p" = String, Path, description = "Project id")),
    request_body = SaveDisplay,
    responses((status = 204, description = "Done"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn save_display(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<SaveDisplay>,
) -> ApiResult<StatusCode> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    h.store
        .save_display(&p_id(&h), &b.slides, b.settings.as_ref())
        .await?;
    st.audit(
        &c.user,
        "display_save",
        Some(&p),
        None,
        json!({ "slides": b.slides }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/thumbnail",
    tag = "slides",
    summary = "A slide's thumbnail, made now when none is stored",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 200, description = "PNG image", content_type = "image/png"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_thumbnail(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> ApiResult<Response> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    match crate::regions::thumbnail(&st, &c.user, &h, &s).await? {
        Some(png) => Ok(([(header::CONTENT_TYPE, "image/png")], png).into_response()),
        None => Err(ApiError::not_found("no thumbnail yet")),
    }
}

#[utoipa::path(
    put,
    path = "/api/v1/projects/{p}/slides/{s}/thumbnail",
    tag = "slides",
    summary = "Store a slide's thumbnail (a PNG the app makes)",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    request_body(content = Vec<u8>, content_type = "image/png"),
    responses((status = 204, description = "Done"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn set_thumbnail(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
    body: axum::body::Bytes,
) -> ApiResult<StatusCode> {
    if !body.starts_with(b"\x89PNG") {
        return Err(ApiError::bad("thumbnails are PNG"));
    }
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    // Everyone in the project would see it.
    let slide = h.store.get_slide(&p_id(&h), &s).await?;
    crate::personal::not_for_everyone(&slide.uri)?;
    h.store.set_thumbnail(&p_id(&h), &s, &body).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Sets of detections larger than this are read one at a time: a whole
/// slide's takes several times its size in memory.
const LARGE_SET: usize = 32 << 20;

/// To hold while a set of so many bytes is decoded.
pub(crate) async fn turn_to_decode(bytes: usize) -> Option<tokio::sync::SemaphorePermit<'static>> {
    static TURN: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    if bytes < LARGE_SET {
        return None;
    }
    TURN.acquire().await.ok()
}

/// A slide's stored detections (an opaque blob the app writes).
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/detections",
    tag = "annotations",
    summary = "A slide's stored detections (an opaque blob the app writes)",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id"), ("format" = Option<u32>, Query, description = "4: the same set in the compact form (version 4), about two thirds the size once compressed; the stored form otherwise"), ("part" = Option<String>, Query, description = "With format=4: outlines (the set without its measurements, for drawing first) or values (the measurements alone, matched by detection id)")),
    responses((status = 200, description = "The detections; 204 when there are none", content_type = "application/octet-stream"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_detections(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
    Query(q): Query<DetectionsQuery>,
) -> ApiResult<Response> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    // Compressed on its way, so its length is said apart from it.
    let answer = |data: Vec<u8>, fingerprint: &str| {
        let bytes = data.len();
        let mut resp = ([(header::CONTENT_TYPE, "application/octet-stream")], data).into_response();
        for (name, value) in [
            (
                FINGERPRINT_HEADER,
                header::HeaderValue::from_str(fingerprint).ok(),
            ),
            (BYTES_HEADER, Some(header::HeaderValue::from(bytes))),
        ] {
            if let Some(v) = value {
                resp.headers_mut()
                    .insert(header::HeaderName::from_static(name), v);
            }
        }
        resp
    };
    match h.store.load_detections(&p_id(&h), &s).await? {
        Some(data) if q.format == Some(4) => {
            let fingerprint = patina_core::Detections::fingerprint(&data);
            let part = q.part.clone();
            let encode: fn(&patina_core::Detections) -> Vec<u8> = match part.as_deref() {
                None | Some("") => patina_core::Detections::encode_compact,
                Some("outlines") => patina_core::Detections::encode_compact_outlines,
                Some("values") => patina_core::Detections::encode_values,
                Some(other) => {
                    return Err(ApiError::bad(format!(
                        "part is outlines or values, not {other}"
                    )));
                }
            };
            let _turn = turn_to_decode(data.len()).await;
            let data = tokio::task::spawn_blocking(move || {
                patina_core::Detections::decode(&data).map(|d| encode(&d))
            })
            .await
            .map_err(ApiError::internal)?
            .map_err(ApiError::internal)?;
            Ok(answer(data, &fingerprint))
        }
        Some(data) => {
            let fingerprint = patina_core::Detections::fingerprint(&data);
            Ok(answer(data, &fingerprint))
        }
        // None yet is the usual case, not an error: browsers log every
        // 404 as one.
        None => Ok(StatusCode::NO_CONTENT.into_response()),
    }
}

/// Replace a slide's detections; they are analysis results, so anyone
/// who may annotate may store them. Programs that don't know the app's own
/// form send GeoJSON.
#[utoipa::path(
    put,
    path = "/api/v1/projects/{p}/slides/{s}/detections",
    tag = "annotations",
    summary = "Replace a slide's detections: the app's own form, or GeoJSON as QuPath writes it",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id"), ("color_by" = Option<String>, Query, description = "With GeoJSON: the measurement to colour them by"), ("min" = Option<f32>, Query, description = "The value at the dark end of that scale"), ("max" = Option<f32>, Query, description = "The value at its bright end"), ("if_match" = Option<String>, Query, description = "Only replace detections whose fingerprint matches this (empty means none stored yet); returns 409 otherwise")),
    request_body(content((Vec<u8> = "application/octet-stream"), (Value = "application/geo+json")), description = "With `application/geo+json`, a FeatureCollection whose features are of `objectType` `cell`, `detection` or `tile`, with their `measurements`"),
    responses((status = 204, description = "Done"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody), (status = 409, description = "The detections have changed since", body = ErrorBody))
)]
pub(crate) async fn set_detections(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
    Query(scale): Query<ScaleQuery>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> ApiResult<StatusCode> {
    let kind = headers.get(header::CONTENT_TYPE).map(|v| v.to_str());
    let geojson = matches!(kind, Some(Ok(k)) if k.starts_with("application/geo+json"));
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    // Read it before it replaces anything: a set nobody can read would take
    // the place of good cells (#816).
    let if_match = scale.if_match.clone();
    let turn = turn_to_decode(body.len()).await;
    let read = tokio::task::spawn_blocking(move || {
        if geojson {
            from_geojson(&body, &scale).map(axum::body::Bytes::from)
        } else {
            patina_core::Detections::decode(&body).map(|_| body)
        }
    });
    let body = read
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::bad)?;
    drop(turn);
    check_detections_match(&h, &s, if_match.as_deref()).await?;
    h.store
        .save_detections(&p_id(&h), &s, Some(body.to_vec()))
        .await?;
    st.notify_changed(
        &p,
        &s,
        json!({ "what": "detections", "fingerprint": patina_core::Detections::fingerprint(&body) }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Refuse a conditional detections save when another set is now stored (#753).
async fn check_detections_match(
    h: &Handle,
    slide: &String,
    expected: Option<&str>,
) -> ApiResult<()> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let stored = h.store.load_detections(&p_id(h), slide).await?;
    let actual = stored.as_deref().map(patina_core::Detections::fingerprint);
    let expected = (!expected.is_empty()).then_some(expected);
    if actual.as_deref() != expected {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "the detections have changed since",
        ));
    }
    Ok(())
}

/// Detections in the form they are kept in, from GeoJSON.
fn from_geojson(body: &[u8], scale: &ScaleQuery) -> Result<Vec<u8>, String> {
    let v: Value = serde_json::from_slice(body).map_err(|e| format!("not GeoJSON: {e}"))?;
    let (mut found, _) = patina_core::Detections::from_geojson(&v);
    if found.is_empty() {
        return Err("no feature has the objectType cell, detection or tile and an outline".into());
    }
    if let Some(column) = &scale.color_by {
        found.color_by(Some(column), scale.min, scale.max)?;
    }
    Ok(found.encode())
}

/// A slide's agent notes and their sessions (see docs/notes.md): the
/// note set as the app keeps it, or 204 when there are none.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/notes",
    tag = "annotations",
    summary = "A slide's agent notes",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 200, description = "The note set: sessions, notes, seq and rev"), (status = 204, description = "No notes"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_notes(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> ApiResult<Response> {
    let (_, access, h) = st.visible(&c.user, &p).await?;
    let sight = st.sight(&c.user, &access, &p, &s).await?;
    match h.store.load_notes(&p_id(&h), &s).await? {
        Some(json) if sight.applies() => {
            let set = patina_core::notes::NoteSet::decode(&json).map_err(ApiError::internal)?;
            let json = sight.notes(set).encode();
            Ok(([(header::CONTENT_TYPE, "application/json")], json).into_response())
        }
        Some(json) => Ok(([(header::CONTENT_TYPE, "application/json")], json).into_response()),
        None => Ok(StatusCode::NO_CONTENT.into_response()),
    }
}

/// The notes' revision, for windows checking whether they have the latest.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/notes/rev",
    tag = "annotations",
    summary = "A slide's notes revision",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 200, description = "{\"rev\": n}, 0 with no notes"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_notes_rev(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> ApiResult<Json<Value>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    Ok(Json(
        json!({ "rev": h.store.notes_rev(&p_id(&h), &s).await? }),
    ))
}

/// Make one change to a slide's notes as the signed-in user: start or end
/// a session, post, change or review a note. A window driven by an agent
/// says so with `via: "agent"` and the agent's name; then the change is
/// the agent's (it may not review findings, and changes only its own
/// notes). Anyone who may annotate the project may take part.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/slides/{s}/notes",
    tag = "annotations",
    summary = "Change a slide's notes",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    request_body(content = Value, description = "{op: start|post|update|review|end, ...} as patina_core::notes::Op, plus via and agent"),
    responses((status = 200, description = "{applied: {id, session}, notes: the note set}"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn change_notes(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
    headers: axum::http::HeaderMap,
    Json(mut b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let via = b.as_object_mut().and_then(|o| o.remove("via"));
    let agent = b.as_object_mut().and_then(|o| o.remove("agent"));
    let by_agent = match via.as_ref().and_then(Value::as_str) {
        Some("agent") => true,
        None if via.is_none() => headers.contains_key(AGENT_HEADER),
        _ => return Err(ApiError::bad("via must be agent")),
    };
    let op: patina_core::notes::Op =
        serde_json::from_value(b).map_err(|e| ApiError::bad(format!("notes: {e}")))?;
    let who = notes_author(&c.user, by_agent, agent.as_ref().and_then(Value::as_str))?;
    let (h, _g, access) = st.writable(&c.user, &p, Action::Annotate).await?;
    let sight = st.sight(&c.user, &access, &p, &s).await?;
    let pid = p_id(&h);
    let mut set = match h.store.load_notes(&pid, &s).await? {
        Some(json) => patina_core::notes::NoteSet::decode(&json).map_err(ApiError::internal)?,
        None => patina_core::notes::NoteSet::new(),
    };
    if by_agent {
        on_slide(&st, &h, &s, &op).await?;
    }
    let mut op = op;
    if let patina_core::notes::Op::Post(post) = &mut op {
        may_be_mentioned(&st, &p, &mut post.mentions).await?;
    }
    let applied = set
        .apply(op, &who, Some(db::now()))
        .map_err(ApiError::bad)?;
    let json = set.encode();
    h.store.save_notes(&pid, &s, Some(json)).await?;
    st.db
        .slide_changed(&p, &s, c.user.id, db::Changed::Note)
        .await?;
    st.notify_changed(&p, &s, json!({ "what": "notes", "rev": set.rev }))
        .await;
    let seen = sight.notes(set).encode();
    Ok(Json(json!({
        "applied": applied,
        "notes": serde_json::from_str::<Value>(&seen).map_err(ApiError::internal)?,
    })))
}

/// Give the people a note mentions their names, and refuse anyone who could
/// not open the project to read it.
async fn may_be_mentioned(
    st: &Server,
    p: &str,
    mentions: &mut [patina_core::notes::Mention],
) -> ApiResult<()> {
    if mentions.len() > patina_core::notes::MAX_MENTIONS {
        return Err(ApiError::bad(format!(
            "mentions: at most {} people",
            patina_core::notes::MAX_MENTIONS
        )));
    }
    for m in mentions {
        // The same answer for no such person, so names can't be guessed.
        let cannot = || {
            ApiError::bad(format!(
                "{} can't open this project; share it with them first",
                m.login
            ))
        };
        let user = st.db.user_by_login(&m.login).await.map_err(|_| cannot())?;
        st.visible(&user, p).await.map_err(|_| cannot())?;
        m.name = crate::shares::Person::from(&user).name().to_owned();
        m.login = user.login;
    }
    Ok(())
}

/// Refuse a note whose place lies wholly off the slide, which nobody could
/// see: an agent's typo or swapped units. A slide that can't be opened now
/// is not checked.
async fn on_slide(
    st: &Server,
    h: &Handle,
    slide: &str,
    op: &patina_core::notes::Op,
) -> ApiResult<()> {
    use patina_core::notes::Op;
    let anchor = match op {
        Op::Post(p) => p.anchor.as_ref(),
        Op::Update { anchor, .. } => anchor.as_ref().and_then(Option::as_ref),
        _ => None,
    };
    let Some([x0, y0, x1, y1]) = anchor.map(patina_core::notes::Anchor::rect) else {
        return Ok(());
    };
    let slide = h.store.get_slide(&p_id(h), &slide.to_owned()).await?;
    let Ok(info) = st.known_info(&slide.uri).await else {
        return Ok(());
    };
    let (w, h) = (info.width() as f64, info.height() as f64);
    if x1 < 0.0 || y1 < 0.0 || x0 > w || y0 > h {
        return Err(ApiError::bad(format!(
            "the note's place ({x0:.0}, {y0:.0} to {x1:.0}, {y1:.0}) lies outside the slide, which is {w:.0} x {h:.0} pixels"
        )));
    }
    Ok(())
}

#[derive(Deserialize, utoipa::IntoParams)]
pub(crate) struct NotesWait {
    /// The rev to wait past; default: now.
    since: Option<u64>,
    /// Seconds to wait, at most 100 (default 50).
    timeout: Option<f64>,
    /// The agent's name, to leave out its own changes.
    agent: Option<String>,
}

/// Wait until someone else changes a slide's notes: replies, asks, reviews
/// a finding, or pauses, resumes or stops the caller's agent session.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/notes/changes",
    tag = "annotations",
    summary = "Wait for changes to a slide's notes",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id"), NotesWait),
    responses((status = 200, description = "{rev, notes, sessions, timed_out}"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn wait_notes(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
    headers: axum::http::HeaderMap,
    Query(q): Query<NotesWait>,
) -> ApiResult<Json<Value>> {
    let (_, access, h) = st.visible(&c.user, &p).await?;
    let sight = st.sight(&c.user, &access, &p, &s).await?;
    let by_agent = q.agent.is_some() || headers.contains_key(AGENT_HEADER);
    let who = notes_author(&c.user, by_agent, q.agent.as_deref())?;
    let pid = p_id(&h);
    let load = || async {
        let set = match h.store.load_notes(&pid, &s).await? {
            Some(json) => patina_core::notes::NoteSet::decode(&json).map_err(ApiError::internal)?,
            None => patina_core::notes::NoteSet::new(),
        };
        Ok::<_, ApiError>(sight.notes(set))
    };
    let since = match q.since {
        Some(v) => v,
        None => load().await?.rev,
    };
    let timeout = q.timeout.unwrap_or(50.0).clamp(0.0, 100.0);
    let until = tokio::time::Instant::now() + std::time::Duration::from_secs_f64(timeout);
    loop {
        let set = load().await?;
        let (notes, sessions) = set.changes_since(since, &who);
        let now = tokio::time::Instant::now();
        if !notes.is_empty() || !sessions.is_empty() || now >= until {
            let timed_out = notes.is_empty() && sessions.is_empty();
            return Ok(Json(json!({
                "rev": set.rev.max(since),
                "notes": notes,
                "sessions": sessions.iter().map(|x| json!({
                    "id": x.id, "status": x.status.name(), "held_by": x.held_by,
                })).collect::<Vec<_>>(),
                "timed_out": timed_out,
            })));
        }
        tokio::time::sleep((until - now).min(std::time::Duration::from_millis(500))).await;
    }
}

/// Who a notes change is from: the signed-in person, or their agent.
pub(crate) fn notes_author(
    user: &User,
    by_agent: bool,
    agent: Option<&str>,
) -> ApiResult<patina_core::notes::Author> {
    let person = if user.display_name.trim().is_empty() {
        user.login.clone()
    } else {
        user.display_name.clone()
    };
    Ok(if by_agent {
        let name = agent.map(str::trim).unwrap_or("agent");
        if name.is_empty() || name.len() > 60 {
            return Err(ApiError::bad("agent: 1 to 60 characters"));
        }
        patina_core::notes::Author {
            name: name.to_owned(),
            by_person: false,
            user: user.login.clone(),
            source: "mcp".into(),
        }
    } else {
        patina_core::notes::Author {
            name: person,
            by_person: true,
            user: user.login.clone(),
            source: "person".into(),
        }
    })
}

#[utoipa::path(
    delete,
    path = "/api/v1/projects/{p}/slides/{s}/detections",
    tag = "annotations",
    summary = "Delete a slide's detections",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id"), ("if_match" = Option<String>, Query, description = "Only delete detections whose fingerprint matches this (empty means none stored yet); returns 409 otherwise")),
    responses((status = 204, description = "Done"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody), (status = 409, description = "The detections have changed since", body = ErrorBody))
)]
pub(crate) async fn delete_detections(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
    Query(q): Query<IfMatchQuery>,
) -> ApiResult<StatusCode> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    check_detections_match(&h, &s, q.if_match.as_deref()).await?;
    h.store.save_detections(&p_id(&h), &s, None).await?;
    st.notify_changed(&p, &s, json!({ "what": "detections", "fingerprint": null }))
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
pub(crate) struct PredictionFormatQuery {
    /// Export format: omitted or `binary` (`PPRD`), `json`, `geojson`, or `csv`.
    #[serde(default)]
    format: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/predictions",
    tag = "annotations",
    summary = "List the prediction layers (score maps and scored points) saved on a slide",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 200, body = Vec<patina_core::PredictionSummary>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list_predictions(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> ApiResult<Json<Vec<patina_core::PredictionSummary>>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let mut list = h.store.list_predictions(&p_id(&h), &s).await?;
    say_outside(&st, &h, &s, &mut list).await;
    Ok(Json(list))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/predictions/{layer}",
    tag = "annotations",
    summary = "Fetch a slide's prediction layer as compact binary (PPRD), JSON, GeoJSON or CSV",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id"), ("layer" = String, Path, description = "Prediction layer id"), ("format" = Option<String>, Query, description = "binary (default, compact PPRD), json, geojson, or csv")),
    responses((status = 200, description = "The prediction layer", content_type = "application/octet-stream"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_prediction(
    State(st): St,
    c: Caller,
    UrlPath((p, s, layer)): UrlPath<(String, String, String)>,
    Query(q): Query<PredictionFormatQuery>,
) -> ApiResult<Response> {
    patina_core::prediction::validate_layer_id(&layer).map_err(ApiError::bad)?;
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let Some(data) = h.store.load_prediction(&p_id(&h), &s, &layer).await? else {
        return Err(ApiError::not_found(format!(
            "prediction layer {layer:?} not found"
        )));
    };
    let fmt = q.format.as_deref().unwrap_or("binary");
    match fmt {
        "" | "binary" => {
            Ok(([(header::CONTENT_TYPE, "application/octet-stream")], data).into_response())
        }
        "json" => {
            let decoded =
                patina_core::PredictionLayer::decode(&data).map_err(ApiError::internal)?;
            Ok(Json(decoded.to_json()).into_response())
        }
        "geojson" => {
            let decoded =
                patina_core::PredictionLayer::decode(&data).map_err(ApiError::internal)?;
            let body = serde_json::to_vec(&decoded.to_geojson()).map_err(ApiError::internal)?;
            Ok(([(header::CONTENT_TYPE, "application/geo+json")], body).into_response())
        }
        "csv" => {
            let decoded =
                patina_core::PredictionLayer::decode(&data).map_err(ApiError::internal)?;
            Ok((
                [(header::CONTENT_TYPE, "text/csv; charset=utf-8")],
                decoded.to_csv(),
            )
                .into_response())
        }
        other => Err(ApiError::bad(format!(
            "prediction format is binary, json, geojson or csv, not {other:?}"
        ))),
    }
}

/// Say which layers lie outside the slide. One that can't be opened now has
/// no size to compare with.
async fn say_outside(
    st: &Server,
    h: &Handle,
    slide: &str,
    layers: &mut [patina_core::PredictionSummary],
) {
    if layers.iter().all(|l| l.reach.is_none()) {
        return;
    }
    let Ok(slide) = h.store.get_slide(&p_id(h), &slide.to_owned()).await else {
        return;
    };
    let Ok(info) = st.known_info(&slide.uri).await else {
        return;
    };
    let size = [info.width() as f64, info.height() as f64];
    for l in layers {
        l.outside = l.reach.and_then(|r| r.outside(size));
    }
}

/// Put back the layer the trash has under `entry`, if the slide has none in
/// its place and the trash has that one.
async fn undone(
    h: &Handle,
    slide: &str,
    layer: &str,
    there: &[patina_core::PredictionSummary],
    entry: &str,
) -> ApiResult<Option<patina_core::PredictionSummary>> {
    if there.iter().any(|l| l.id == layer) {
        return Ok(None);
    }
    match h.store.restore(&p_id(h), entry).await {
        Ok(_) => {}
        Err(patina_core::PatinaError::NotFound(_)) => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let now = h
        .store
        .list_predictions(&p_id(h), &slide.to_owned())
        .await?;
    Ok(now.into_iter().find(|l| l.id == layer))
}

#[utoipa::path(
    put,
    path = "/api/v1/projects/{p}/slides/{s}/predictions/{layer}",
    tag = "annotations",
    summary = "Save or replace a prediction layer on a slide (compact PPRD binary or JSON)",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id"), ("layer" = String, Path, description = "Prediction layer id")),
    request_body(content((Vec<u8> = "application/octet-stream"), (Value = "application/json")), description = "Compact PPRD binary or structured JSON (`kind`: `map` or `points`)"),
    responses((status = 200, body = patina_core::PredictionSummary), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody), (status = 409, description = "Another layer has this id", body = ErrorBody))
)]
pub(crate) async fn set_prediction(
    State(st): St,
    c: Caller,
    UrlPath((p, s, layer)): UrlPath<(String, String, String)>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> ApiResult<Json<patina_core::PredictionSummary>> {
    patina_core::prediction::validate_layer_id(&layer).map_err(ApiError::bad)?;
    let kind = headers.get(header::CONTENT_TYPE).map(|v| v.to_str());
    let is_json = matches!(kind, Some(Ok(k)) if k.starts_with("application/json"));
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let mut parsed = if is_json {
        let v: Value = serde_json::from_slice(&body)
            .map_err(|e| ApiError::bad(format!("invalid JSON: {e}")))?;
        patina_core::PredictionLayer::from_json(&v, Some(&layer)).map_err(ApiError::bad)?
    } else {
        patina_core::PredictionLayer::decode(&body).map_err(ApiError::bad)?
    };
    parsed.id = layer.clone();
    // Undo saves a removed layer again as it was: put back the one in the
    // trash, which still says who saved it. Anyone else's would only be
    // believed because the trash has it.
    let was = patina_core::project::TrashedPrediction::of(
        &s,
        &parsed.summary_with_fingerprint(String::new()),
    );
    let in_trash = was.entry_id();
    // Who saved it is the server's to say, and so is a review, which there is
    // no way to do yet.
    parsed.provenance.created_by.clone_from(&c.user.login);
    parsed.provenance.reviewed = false;
    if parsed.provenance.created_at.is_empty() {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        parsed.provenance.created_at = patina_core::time::rfc3339(secs);
    }
    parsed.validate().map_err(ApiError::bad)?;
    parsed.check_new().map_err(ApiError::bad)?;
    let there = h.store.list_predictions(&p_id(&h), &s).await?;
    if let Some(there) = there.iter().find(|l| l.id == layer)
        && there.name != parsed.name
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            format!(
                "the slide has a prediction layer {:?} under the id {layer:?} already: give this one another name, or remove that one first",
                there.name
            ),
        ));
    }
    let mut summary = match undone(&h, &s, &layer, &there, &in_trash).await? {
        Some(back) => back,
        None => {
            let encoded = parsed.encode();
            let fp = patina_core::prediction::fingerprint(&encoded);
            h.store
                .save_prediction(&p_id(&h), &s, &layer, Some(encoded))
                .await?;
            parsed.summary_with_fingerprint(fp)
        }
    };
    let fp = summary.fingerprint.clone();
    say_outside(&st, &h, &s, std::slice::from_mut(&mut summary)).await;
    st.audit(
        &c.user,
        "prediction_save",
        Some(&p),
        Some(&s),
        json!({ "layer": layer, "kind": summary.kind, "count": summary.count }),
    )
    .await;
    st.notify_changed(
        &p,
        &s,
        json!({ "what": "predictions", "layer": layer, "fingerprint": fp }),
    )
    .await;
    Ok(Json(summary))
}

#[utoipa::path(
    delete,
    path = "/api/v1/projects/{p}/slides/{s}/predictions/{layer}",
    tag = "annotations",
    summary = "Move a slide's prediction layer to the project's trash",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id"), ("layer" = String, Path, description = "Prediction layer id")),
    responses((status = 204, description = "Done"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn delete_prediction(
    State(st): St,
    c: Caller,
    UrlPath((p, s, layer)): UrlPath<(String, String, String)>,
) -> ApiResult<StatusCode> {
    patina_core::prediction::validate_layer_id(&layer).map_err(ApiError::bad)?;
    let (h, _g, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    h.store.save_prediction(&p_id(&h), &s, &layer, None).await?;
    st.audit(
        &c.user,
        "prediction_delete",
        Some(&p),
        Some(&s),
        json!({ "layer": layer }),
    )
    .await;
    st.notify_changed(
        &p,
        &s,
        json!({ "what": "predictions", "layer": layer, "fingerprint": null }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/trash",
    tag = "projects",
    summary = "What was removed from a project",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, body = Vec<TrashEntry>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list_trash(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Vec<TrashEntry>>> {
    let (_, access, h) = st.visible(&c.user, &p).await?;
    access
        .check(Action::Organise)
        .map_err(ApiError::forbidden)?;
    Ok(Json(h.store.list_trash(&p_id(&h)).await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/trash/{entry}/restore",
    tag = "projects",
    summary = "Put something back from a project's trash",
    params(("p" = String, Path, description = "Project id"), ("entry" = String, Path, description = "The entry's id in the trash")),
    responses((status = 200, body = Restored), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn restore(
    State(st): St,
    c: Caller,
    UrlPath((p, entry)): UrlPath<(String, String)>,
) -> ApiResult<Json<Restored>> {
    let (h, _g, _) = st.writable(&c.user, &p, Action::Organise).await?;
    let back = h.store.restore(&p_id(&h), &entry).await?;
    if back.kind == "slide" {
        st.sync_images(&p, &h).await?;
    }
    st.audit(
        &c.user,
        "trash_restore",
        Some(&p),
        Some(&back.id),
        json!({ "kind": back.kind, "name": back.name }),
    )
    .await;
    if back.kind == "slide" {
        // Its PHI status belongs to its file, and is mostly known still.
        if st.check_phi_on_add() && st.db.phi(&p, &back.id).await.is_ok_and(|s| s == "unknown") {
            let s = h.store.get_slide(&p_id(&h), &back.id).await?;
            st.start_phi_check(&c.user, &p, vec![(s.id, s.uri)]).await;
        }
    } else if back.kind == "annotations" {
        let set = h.store.load_annotations(&p_id(&h), &back.id).await?;
        let (n, json_text) = (
            set.features["features"].as_array().map_or(0, Vec::len),
            set.features.to_string(),
        );
        let (by, rev) = (&c.user.login, set.revision);
        st.db
            .add_revision(&p, &back.id, rev, by, None, n, &json_text)
            .await?;
        st.prune_revisions(&p, &back.id).await;
        st.notify_changed(
            &p,
            &back.id,
            json!({ "what": "annotations", "revision": rev }),
        )
        .await;
    } else if back.kind == patina_core::project::TrashedPrediction::KIND {
        st.notify_changed(&p, &back.id, json!({ "what": "predictions" }))
            .await;
    }
    Ok(Json(back))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Relink {
    from: String,
    to: String,
}

/// Relinking points slides at other server paths, so only administrators
/// may do it.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/relink",
    tag = "projects",
    summary = "Point slides at a moved folder (administrators)",
    params(("p" = String, Path, description = "Project id")),
    request_body = Relink,
    responses((status = 200, body = Count), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn relink(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<Relink>,
) -> ApiResult<Json<Count>> {
    require_admin(&c.user)?;
    let (h, _g, _) = st.writable(&c.user, &p, Action::Manage).await?;
    let count = h.store.relink(&p_id(&h), &b.from, &b.to).await?;
    st.sync_images(&p, &h).await?;
    st.sources.invalidate_all();
    st.tiles.invalidate_all();
    st.audit(
        &c.user,
        "relink",
        Some(&p),
        None,
        json!({ "from": b.from, "to": b.to, "count": count }),
    )
    .await;
    Ok(Json(Count { count }))
}

// ---- annotations ----

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/annotations",
    tag = "annotations",
    summary = "A slide's annotations as GeoJSON, with their revision",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 200, body = AnnotationSet), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn load_annotations(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> ApiResult<Json<AnnotationSet>> {
    let (_, access, h) = st.visible(&c.user, &p).await?;
    let sight = st.sight(&c.user, &access, &p, &s).await?;
    let mut set = h.store.load_annotations(&p_id(&h), &s).await?;
    set.features = sight.split(set.features).0;
    set.others_hidden = sight.reading();
    Ok(Json(set))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct SaveAnnotations {
    features: Value,
    base_revision: u64,
    /// `agent` or `script` when automation made the changes on the
    /// caller's behalf (a window driven over the viewer relay); recorded
    /// with the revision.
    #[serde(default)]
    via: Option<String>,
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
pub(crate) struct Saved {
    revision: u64,
}

#[utoipa::path(
    put,
    path = "/api/v1/projects/{p}/slides/{s}/annotations",
    tag = "annotations",
    summary = "Save a slide's annotations; fails with 409 if someone saved since base_revision",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    request_body = SaveAnnotations,
    responses((status = 200, body = Saved), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody), (status = 409, description = "Someone else saved first", body = ErrorBody))
)]
pub(crate) async fn save_annotations(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
    headers: axum::http::HeaderMap,
    Json(b): Json<SaveAnnotations>,
) -> ApiResult<Json<Saved>> {
    // The server's own MCP marks its calls; a window says so in the body.
    let via = match b.via.as_deref() {
        Some(v @ ("agent" | "script")) => Some(v),
        Some(other) => {
            return Err(ApiError::bad(format!(
                "via must be agent or script, not {other}"
            )));
        }
        None => headers.contains_key(AGENT_HEADER).then_some("agent"),
    };
    // Seeing the project is enough to get this far; each feature is then
    // checked against its owner.
    let (h, _g, access) = st.writable(&c.user, &p, Action::View).await?;
    let pid = p_id(&h);
    let current = h.store.load_annotations(&pid, &s).await?;
    if current.revision != b.base_revision {
        return Err(PatinaError::Conflict {
            expected: b.base_revision,
            actual: current.revision,
        }
        .into());
    }
    let sight = st.sight(&c.user, &access, &p, &s).await?;
    // What this person can't see stays as it is, whatever they send.
    let (seen, hidden) = sight.split(current.features);
    let sent = sight.sent(&seen, &hidden, b.features);
    let (mut features, changes) = annotations::check_save_with(
        &access,
        &seen,
        sent,
        &db::now(),
        headers.contains_key(AGENT_HEADER),
    )
    .map_err(|why| {
        if why.starts_with("Cannot") || why.starts_with("You") {
            ApiError::forbidden(why)
        } else {
            ApiError::bad(why)
        }
    })?;
    // The count is of what the saver sees, who is told it in the history.
    let n = features["features"].as_array().map_or(0, Vec::len);
    if let Some(list) = features["features"].as_array_mut() {
        list.extend(hidden);
    }
    let json_text = features.to_string();
    let usage = st
        .check_annotation_limits(&c.user, &p, &s, &features)
        .await?;
    let revision = h
        .store
        .save_annotations(&pid, &s, features, b.base_revision)
        .await?;
    st.db
        .add_revision(&p, &s, revision, &c.user.login, via, n, &json_text)
        .await?;
    st.prune_revisions(&p, &s).await;
    if let Some(bytes) = usage {
        st.db
            .set_annotation_usage(&c.user.login, &p, &s, bytes)
            .await?;
    }
    if changes.added + changes.changed + changes.deleted > 0 {
        st.db
            .slide_changed(&p, &s, c.user.id, db::Changed::Annotation)
            .await?;
    }
    st.audit(
        &c.user,
        "annotations_save",
        Some(&p),
        Some(&s),
        json!({
            "revision": revision,
            "added": changes.added,
            "changed": changes.changed,
            "deleted": changes.deleted,
            "via": via,
        }),
    )
    .await;
    st.notify_changed(
        &p,
        &s,
        json!({ "what": "annotations", "revision": revision }),
    )
    .await;
    Ok(Json(Saved { revision }))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/annotations/revisions",
    tag = "annotations",
    summary = "The saved revisions of a slide's annotations",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 200, body = Vec<RevisionInfo>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn annotation_revisions(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> ApiResult<Json<Vec<RevisionInfo>>> {
    let (_, access, _) = st.visible(&c.user, &p).await?;
    let sight = st.sight(&c.user, &access, &p, &s).await?;
    let mut all = st.db.revisions(&p, &s).await?;
    all.retain(|r| !sight.hides(Some(&r.saved_by), Some(&r.saved_at)));
    Ok(Json(all))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/annotations/revisions/{r}",
    tag = "annotations",
    summary = "A slide's annotations as they were at a revision",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id"), ("r" = u64, Path, description = "Annotation revision")),
    responses((status = 200, body = AnnotationSet), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn annotations_at(
    State(st): St,
    c: Caller,
    UrlPath((p, s, r)): UrlPath<(String, String, u64)>,
) -> ApiResult<Json<AnnotationSet>> {
    let (_, access, _) = st.visible(&c.user, &p).await?;
    let sight = st.sight(&c.user, &access, &p, &s).await?;
    let text = st
        .db
        .revision(&p, &s, r)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("revision {r}")))?;
    let features = serde_json::from_str(&text).map_err(ApiError::internal)?;
    Ok(Json(AnnotationSet {
        revision: r,
        features: sight.split(features).0,
        others_hidden: sight.reading(),
    }))
}

// ---- pixels ----

pub(crate) async fn slide_source(
    st: &Server,
    c: &Caller,
    p: &str,
    s: &str,
) -> ApiResult<(String, Arc<dyn TileSource>)> {
    let (_, _, h) = st.visible(&c.user, p).await?;
    let slide = h.store.get_slide(&p_id(&h), &s.to_owned()).await?;
    st.open_for(&c.user, slide.uri).await
}

/// An image's source, if `c` may see it.
/// An image's file, opened, and whether its pixels are public
/// (`[slides] public_tiles`): those need no sign-in, and shared caches may
/// keep them. Any other image needs a caller who can see a project that
/// uses it.
pub(crate) async fn image_source(
    st: &Server,
    c: Option<&Caller>,
    image: &str,
) -> ApiResult<(String, Arc<dyn TileSource>, bool)> {
    if let Some(row) = st.db.image(image).await?
        && st.cfg.slides.is_public(&row.uri, &row.phi)
    {
        let (uri, source) = open_cached(st, row.uri).await?;
        return Ok((uri, source, true));
    }
    let c = c.ok_or_else(|| ApiError::unauthorized("sign in first"))?;
    let row = st.image_visible(&c.user, image).await?;
    let (uri, source) = st.open_for(&c.user, row.uri).await?;
    Ok((uri, source, false))
}

/// Open `uri` through the server's open-slide cache, which every project
/// and image route shares, keyed by the file.
pub(crate) async fn open_cached(
    st: &Server,
    uri: String,
) -> ApiResult<(String, Arc<dyn TileSource>)> {
    open_slide(st, uri, true).await
}

/// As [`open_cached`], for one look: a slide that was not open is let go of
/// after it.
pub(crate) async fn open_once(
    st: &Server,
    uri: String,
) -> ApiResult<(String, Arc<dyn TileSource>)> {
    open_slide(st, uri, false).await
}

async fn open_slide(
    st: &Server,
    uri: String,
    keep: bool,
) -> ApiResult<(String, Arc<dyn TileSource>)> {
    let key = uri.clone();
    let source = tokio::task::spawn_blocking({
        let st_sources = st.sources.clone();
        move || -> ApiResult<Arc<dyn TileSource>> {
            if let Some(s) = st_sources.get(&uri) {
                return Ok(s);
            }
            let s = open_uri(&uri)?;
            if keep {
                st_sources.insert(uri, s.clone());
            }
            Ok(s)
        }
    })
    .await
    .map_err(ApiError::internal)??;
    Ok((key, source))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/info",
    tag = "pixels",
    summary = "A slide's size, pyramid levels, tile size, pixel size and channels",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    responses((status = 200, body = SlideInfo), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn slide_info(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
) -> ApiResult<Json<SlideInfo>> {
    let (_, source) = slide_source(&st, &c, &p, &s).await?;
    Ok(Json(source.info().clone()))
}

/// `?format=` on a slide's detections.
#[derive(Deserialize)]
pub(crate) struct DetectionsQuery {
    #[serde(default)]
    format: Option<u32>,
    /// With `format=4`: `outlines` (no measurements) or `values` (the
    /// measurements alone, by id).
    #[serde(default)]
    part: Option<String>,
}

/// How detections sent as GeoJSON are coloured.
#[derive(Deserialize)]
pub(crate) struct ScaleQuery {
    color_by: Option<String>,
    min: Option<f32>,
    max: Option<f32>,
    #[serde(default)]
    if_match: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct IfMatchQuery {
    #[serde(default)]
    if_match: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct TileQuery {
    /// Channels to send, as `0,3,5`, for multichannel slides; all when
    /// left out. A viewer shows a few of many channels at a time.
    #[serde(default)]
    pub(crate) c: Option<String>,
    /// `view`: multichannel tiles as view tiles (8-bit JPEG per channel,
    /// `application/x-patina-view`) rather than raw planes.
    #[serde(default)]
    enc: Option<String>,
}

impl TileQuery {
    pub(crate) fn view(&self) -> Result<bool, ApiError> {
        match self.enc.as_deref() {
            None | Some("") | Some("raw") => Ok(false),
            Some("view") => Ok(true),
            Some(e) => Err(ApiError::bad(format!("enc takes raw or view, not {e:?}"))),
        }
    }
}

/// The channel list of a tile request, checked and in a canonical form.
pub(crate) fn tile_channels_query(q: Option<&str>) -> Result<Option<Vec<u32>>, ApiError> {
    let Some(q) = q.filter(|q| !q.is_empty()) else {
        return Ok(None);
    };
    q.split(',')
        .map(|c| {
            c.trim()
                .parse::<u32>()
                .map_err(|_| ApiError::bad(format!("bad channel list {q:?}")))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/tiles/{level}/{col}/{row}",
    tag = "pixels",
    summary = "One tile of the slide, as JPEG or PNG",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id"), ("level" = u32, Path, description = "Pyramid level (0 is full resolution)"), ("col" = u64, Path, description = "Tile column"), ("row" = u64, Path, description = "Tile row"), ("c" = Option<String>, Query, description = "Channels to send, as 0,3,5 (multichannel slides); all when left out"), ("enc" = Option<String>, Query, description = "raw (default) or view: multichannel tiles as 8-bit JPEG per channel (application/x-patina-view)")),
    responses((status = 200, description = "The tile image", content_type = "image/jpeg"), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn slide_tile(
    State(st): St,
    c: Caller,
    headers: axum::http::HeaderMap,
    UrlPath((p, s, level, col, row)): UrlPath<(String, String, u32, u64, u64)>,
    Query(q): Query<TileQuery>,
) -> ApiResult<Response> {
    let channels = tile_channels_query(q.c.as_deref())?;
    let view = q.view()?;
    let (uri, source) = slide_source(&st, &c, &p, &s).await?;
    // An agent asks for one tile to look at it: a viewer's tiles come
    // without the header, by the hundred, and are not recorded.
    let agent = headers.contains_key(AGENT_HEADER);
    let info = source.info().clone();
    if agent && !info.channels.is_rgb() {
        return Err(ApiError::bad(
            "a multichannel slide's tiles are raw channel data, not a picture: use get_region, which draws the channels you name",
        ));
    }
    let out = tile_response(&st, uri, source, channels, view, level, col, row, false).await?;
    if agent {
        crate::regions::record_tile(&st, &c, (&p, &s), &info, (level, col, row)).await?;
    }
    Ok(out)
}

/// One tile as JPEG or PNG, through the server's tile cache (keyed by the
/// file, so every project and image route shares it).
#[allow(clippy::too_many_arguments)]
async fn tile_response(
    st: &Server,
    uri: String,
    source: Arc<dyn TileSource>,
    channels: Option<Vec<u32>>,
    view: bool,
    level: u32,
    col: u64,
    row: u64,
    public: bool,
) -> ApiResult<Response> {
    let respond = if public {
        pixels::image_response
    } else {
        pixels::private_image_response
    };
    let key = (
        tile_cache_uri(&uri, channels.as_deref(), view),
        level,
        col,
        row,
    );
    if let Some(t) = st.tiles.get(&key) {
        return Ok(respond(t.0, t.1.clone()));
    }
    let tk = TileKey::new(level, col, row);
    let (mime, bytes) = tokio::task::spawn_blocking(move || {
        pixels::read_tile(&source, &uri, tk, channels.as_deref(), view)
    })
    .await
    .map_err(ApiError::internal)??;
    st.tiles.insert(key, Arc::new((mime, bytes.clone())));
    Ok(respond(mime, bytes))
}

/// The tile caches' key for a tile of `uri`: with the channels and
/// encoding asked for.
pub(crate) fn tile_cache_uri(uri: &str, channels: Option<&[u32]>, view: bool) -> String {
    let mut key = uri.to_owned();
    if let Some(cs) = channels {
        key.push_str("?c=");
        key.push_str(&cs.iter().map(u32::to_string).collect::<Vec<_>>().join(","));
    }
    if view {
        key.push_str(if channels.is_some() {
            "&enc=view"
        } else {
            "?enc=view"
        });
    }
    key
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/associated/{name}",
    tag = "pixels",
    summary = "An associated image, such as the label or macro",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id"), ("name" = String, Path, description = "Associated image name, such as label or macro")),
    responses((status = 200, description = "The image", content_type = "image/png"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn slide_associated(
    State(st): St,
    c: Caller,
    UrlPath((p, s, name)): UrlPath<(String, String, String)>,
) -> ApiResult<Response> {
    let (_, source) = slide_source(&st, &c, &p, &s).await?;
    associated_response(source, name, false).await
}

async fn associated_response(
    source: Arc<dyn TileSource>,
    name: String,
    public: bool,
) -> ApiResult<Response> {
    let (mime, bytes) = tokio::task::spawn_blocking(move || {
        let t = pixels::pollster_block_on(source.associated(&name))?;
        pixels::encode(t, false)
    })
    .await
    .map_err(ApiError::internal)??;
    Ok(if public {
        pixels::image_response(mime, bytes)
    } else {
        pixels::private_image_response(mime, bytes)
    })
}

// ---- images ----
//
// A project slide's pixels, by its image (`crate::db` image tables) rather
// than by project: the URL clients get for a linked slide, the same for
// every project that uses the file. Anyone who can see one of those
// projects may read it.

#[utoipa::path(
    get,
    path = "/api/v1/images/{i}/info",
    tag = "pixels",
    summary = "An image's size, pyramid levels, tile size, pixel size and channels",
    params(("i" = String, Path, description = "Image id")),
    responses((status = 200, body = SlideInfo), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn image_info(
    State(st): St,
    c: Option<Caller>,
    UrlPath(i): UrlPath<String>,
) -> ApiResult<Json<SlideInfo>> {
    let (_, source, _) = image_source(&st, c.as_ref(), &i).await?;
    Ok(Json(source.info().clone()))
}

#[utoipa::path(
    get,
    path = "/api/v1/images/{i}/stats",
    tag = "pixels",
    summary = "Intensity statistics of each channel of a multichannel image",
    description = "Read once from a level of about a megapixel and kept, so a viewer can set channel ranges without downloading raw pixels. 404 for RGB images.",
    params(("i" = String, Path, description = "Image id")),
    responses((status = 200, body = Vec<patina_core::ChannelStats>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found, or an RGB image", body = ErrorBody))
)]
pub(crate) async fn image_stats(
    State(st): St,
    c: Option<Caller>,
    UrlPath(i): UrlPath<String>,
) -> ApiResult<Json<Vec<patina_core::ChannelStats>>> {
    let (uri, source, _) = image_source(&st, c.as_ref(), &i).await?;
    if source.info().channels.is_rgb() {
        return Err(ApiError::not_found("RGB images have no channel statistics"));
    }
    let stats = tokio::task::spawn_blocking(move || {
        crate::regions::stats(&st.channel_stats, &uri, source.as_ref())
    })
    .await
    .map_err(ApiError::internal)??;
    Ok(Json(stats.as_ref().clone()))
}

#[utoipa::path(
    get,
    path = "/api/v1/images/{i}/tiles/{level}/{col}/{row}",
    tag = "pixels",
    summary = "One tile of an image, as JPEG (or PNG for multichannel images)",
    params(("i" = String, Path, description = "Image id"), ("level" = u32, Path, description = "Pyramid level, 0 = full resolution"), ("col" = u64, Path, description = "Tile column"), ("row" = u64, Path, description = "Tile row"), ("c" = Option<String>, Query, description = "Channels to send, as 0,3,5"), ("enc" = Option<String>, Query, description = "raw (default) or view: multichannel tiles as 8-bit JPEG per channel (application/x-patina-view)")),
    responses((status = 200, description = "The tile", content_type = "image/jpeg"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn image_tile(
    State(st): St,
    c: Option<Caller>,
    UrlPath((i, level, col, row)): UrlPath<(String, u32, u64, u64)>,
    Query(q): Query<TileQuery>,
) -> ApiResult<Response> {
    let channels = tile_channels_query(q.c.as_deref())?;
    let view = q.view()?;
    let (uri, source, public) = image_source(&st, c.as_ref(), &i).await?;
    tile_response(&st, uri, source, channels, view, level, col, row, public).await
}

#[utoipa::path(
    get,
    path = "/api/v1/images/{i}/associated/{name}",
    tag = "pixels",
    summary = "An image's associated image, such as the label or macro",
    params(("i" = String, Path, description = "Image id"), ("name" = String, Path, description = "Associated image name, such as label or macro")),
    responses((status = 200, description = "The image", content_type = "image/png"), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn image_associated(
    State(st): St,
    c: Option<Caller>,
    UrlPath((i, name)): UrlPath<(String, String)>,
) -> ApiResult<Response> {
    let (_, source, public) = image_source(&st, c.as_ref(), &i).await?;
    associated_response(source, name, public).await
}

// ---- server files ----

#[derive(Deserialize)]
pub(crate) struct FilesQuery {
    #[serde(default)]
    dir: Option<String>,
}

#[derive(Serialize, Deserialize, utoipa::ToSchema)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub dir: bool,
}

/// Browse the slide folders, so a client can pick files to add. With no
/// `dir`, lists the folders themselves.
#[utoipa::path(
    get,
    path = "/api/v1/files",
    tag = "files",
    summary = "Browse the server's slide folders to pick files to add",
    params(("dir" = Option<String>, Query, description = "A folder; the slide folders themselves when left out")),
    responses((status = 200, body = Vec<FileEntry>), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list_files(
    State(st): St,
    c: Caller,
    Query(q): Query<FilesQuery>,
) -> ApiResult<Json<Vec<FileEntry>>> {
    if st.cfg.slides.sources == crate::limits::SlideSources::Catalog {
        return Ok(Json(Vec::new()));
    }
    let Some(dir) = q.dir else {
        let folders = st.cfg.slide_roots.iter().map(|r| FileEntry {
            name: r.display().to_string(),
            path: r.display().to_string(),
            dir: true,
        });
        // Then the storage locations, by their description when they have one.
        let locations = patina_slide::locations::all()
            .into_iter()
            .map(|l| FileEntry {
                name: l.description.clone().unwrap_or_else(|| l.name.clone()),
                path: format!("{}{}/", patina_slide::locations::SCHEME, l.name),
                dir: true,
            });
        return Ok(Json(folders.chain(locations).collect()));
    };
    if patina_slide::locations::is_location_url(&dir) {
        let list = tokio::task::spawn_blocking(move || patina_slide::locations::list(&dir))
            .await
            .map_err(|e| ApiError::bad(e.to_string()))?
            .map_err(|e| ApiError::bad(e.to_string()))?;
        let exts = patina_slide::supported_extensions();
        return Ok(Json(
            list.into_iter()
                .filter(|e| {
                    e.dir || {
                        let ext = e.name.rsplit_once('.').map(|(_, x)| x.to_lowercase());
                        ext.is_some_and(|x| exts.contains(&x.as_str()))
                    }
                })
                .map(|e| FileEntry {
                    // OME-Zarr "files" are folders; show them as slides.
                    dir: e.dir && !e.name.to_lowercase().ends_with(".zarr"),
                    path: if e.dir && e.name.to_lowercase().ends_with(".zarr") {
                        e.url.trim_end_matches('/').to_owned()
                    } else {
                        e.url
                    },
                    name: e.name,
                })
                .collect(),
        ));
    }
    st.check_slide_path(&c.user, &dir)?;
    let mut out = Vec::new();
    for e in std::fs::read_dir(&dir).map_err(|e| ApiError::bad(format!("{dir}: {e}")))? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = e.path();
        let is_dir = path.is_dir();
        // OME-Zarr "files" are folders; show them as slides.
        let slide = !is_dir || name.ends_with(".zarr");
        if slide && !is_dir {
            let ext = path
                .extension()
                .map(|x| x.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !patina_slide::supported_extensions().contains(&ext.as_str()) {
                continue;
            }
        }
        out.push(FileEntry {
            name,
            path: path.display().to_string(),
            dir: is_dir && !name_is_zarr(&path),
        });
    }
    out.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| patina_core::project::natural_cmp(&a.name, &b.name))
    });
    Ok(Json(out))
}

fn name_is_zarr(p: &Path) -> bool {
    p.extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("zarr"))
}

// ---- audit ----

#[derive(Deserialize)]
pub(crate) struct AuditQuery {
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    before: Option<i64>,
    #[serde(default)]
    limit: Option<usize>,
}

/// Admins read the whole log; a project's owner (or a group owner) reads
/// that project's entries.
#[utoipa::path(
    get,
    path = "/api/v1/audit",
    tag = "audit",
    summary = "The audit log: all of it for administrators, a project's for its owners",
    params(("project" = Option<String>, Query, description = "Only this project"), ("before" = Option<i64>, Query, description = "Entries before this id, for paging"), ("limit" = Option<usize>, Query, description = "At most this many (default 100)")),
    responses((status = 200, body = Vec<AuditEntry>), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody))
)]
pub(crate) async fn audit_log(
    State(st): St,
    c: Caller,
    Query(q): Query<AuditQuery>,
) -> ApiResult<Json<Vec<AuditEntry>>> {
    match &q.project {
        Some(p) => {
            let (_, access, _) = st.visible(&c.user, p).await?;
            access.check(Action::Manage).map_err(ApiError::forbidden)?;
        }
        None => require_admin(&c.user)?,
    }
    let limit = q.limit.unwrap_or(200).min(1000);
    Ok(Json(
        st.db
            .audit_log(q.project.as_deref(), q.before, limit)
            .await?,
    ))
}

/// The `/api/v1` routes.
pub fn api(server: Arc<Server>) -> Router {
    server.audit_jobs();
    server.resume_jobs();
    let project = "/api/v1/projects/{p}";
    let slide = "/api/v1/projects/{p}/slides/{s}";
    Router::new()
        .route("/api/v1/server", get(server_info))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/guest", post(guest_login))
        .route(
            "/api/v1/auth/session",
            post(session_login).delete(session_logout),
        )
        .route("/api/v1/auth/sign-in-link", post(new_sign_in_link))
        .route("/api/v1/server/stop", post(stop_server))
        .route("/api/v1/viewers", get(crate::viewers::list))
        .route("/api/v1/viewers/connect", get(crate::viewers::connect))
        .route("/api/v1/viewers/call", post(crate::viewers::call))
        .route("/api/v1/viewers/open", post(crate::viewers::open))
        .route("/api/v1/viewers/start", post(crate::viewers::start))
        .route("/api/v1/viewers/{v}", get(crate::viewers::get_one))
        .route(
            "/api/v1/auth/oidc/{provider}/authorize",
            get(crate::sso::authorize),
        )
        .route("/api/v1/auth/oidc/callback", get(crate::sso::callback))
        .route("/api/v1/auth/token", post(crate::sso::token))
        .route("/api/v1/auth/device", post(crate::sso::device_start))
        .route(
            "/device",
            get(crate::sso::device_page).post(crate::sso::device_post),
        )
        .route("/api/v1/me", get(me))
        .route(
            "/api/v1/me/hugging-face",
            get(crate::personal::get_account)
                .put(crate::personal::connect)
                .delete(crate::personal::disconnect),
        )
        .route("/api/v1/terms", get(get_terms))
        .route("/api/v1/terms/accept", post(accept_terms))
        .route("/api/v1/users", get(list_users).post(create_user))
        .route("/api/v1/users/{login}", axum::routing::patch(update_user))
        .route("/api/v1/groups", get(list_groups).post(create_group))
        .route("/api/v1/groups/{id}", axum::routing::patch(update_group))
        .route("/api/v1/groups/{id}/members", get(group_members))
        .route(
            "/api/v1/groups/{id}/members/{login}",
            put(set_member).delete(remove_member),
        )
        .route("/api/v1/projects", get(list_projects).post(create_project))
        .route(
            project,
            get(get_project)
                .patch(update_project)
                .delete(delete_project),
        )
        .route(&format!("{project}/access"), get(get_access))
        .route(
            &format!("{project}/slides"),
            get(list_slides).post(add_slide),
        )
        .route(
            &format!("{project}/slides/query"),
            get(all_slides).post(query_slides),
        )
        .route(&format!("{project}/slides/remove"), post(remove_slides))
        .route(&format!("{project}/slides/register"), post(register_slides))
        .route(&format!("{project}/phi"), get(list_phi).put(set_phi))
        .route(slide, get(get_slide).patch(update_slide))
        .route(&format!("{slide}/info"), get(slide_info))
        .route(
            &format!("{slide}/tiles/{{level}}/{{col}}/{{row}}"),
            get(slide_tile),
        )
        .route(
            &format!("{slide}/associated/{{name}}"),
            get(slide_associated),
        )
        .route(&format!("{slide}/display"), get(load_display))
        .route("/api/v1/images/{i}/info", get(image_info))
        .route("/api/v1/images/{i}/stats", get(image_stats))
        .route(
            "/api/v1/images/{i}/tiles/{level}/{col}/{row}",
            get(image_tile),
        )
        .route(
            "/api/v1/images/{i}/associated/{name}",
            get(image_associated),
        )
        .route(
            &format!("{slide}/thumbnail"),
            get(get_thumbnail).put(set_thumbnail),
        )
        .route(
            &format!("{slide}/detections"),
            get(get_detections)
                .put(set_detections)
                .delete(delete_detections),
        )
        .route(&format!("{slide}/predictions"), get(list_predictions))
        .route(
            &format!("{slide}/predictions/{{layer}}"),
            get(get_prediction)
                .put(set_prediction)
                .delete(delete_prediction),
        )
        .route(
            &format!("{slide}/annotations"),
            get(load_annotations).put(save_annotations),
        )
        .route(&format!("{slide}/notes"), get(get_notes).post(change_notes))
        .route(&format!("{slide}/notes/rev"), get(get_notes_rev))
        .route(&format!("{slide}/notes/changes"), get(wait_notes))
        .route(&format!("{slide}/here"), get(crate::here::connect))
        .route(
            &format!("{slide}/annotations/revisions"),
            get(annotation_revisions),
        )
        .route(
            &format!("{slide}/annotations/revisions/{{r}}"),
            get(annotations_at),
        )
        .route(
            &format!("{project}/datasets"),
            get(list_datasets).post(create_dataset),
        )
        .route(
            &format!("{project}/datasets/{{d}}"),
            axum::routing::patch(update_dataset).delete(delete_dataset),
        )
        .route(&format!("{project}/datasets/{{d}}/link"), post(link_slides))
        .route(
            &format!("{project}/datasets/{{d}}/unlink"),
            post(unlink_slides),
        )
        .route(&format!("{project}/tags"), get(list_tags))
        .route(&format!("{project}/tags/apply"), post(tag_slides))
        .route(
            &format!("{project}/tags/{{tag}}"),
            axum::routing::patch(update_tag).delete(delete_tag),
        )
        .route(&format!("{project}/metadata/set"), post(set_metadata))
        .route(&format!("{project}/metadata/remove"), post(remove_metadata))
        .route(
            &format!("{project}/metadata/sources/{{source}}"),
            put(replace_metadata_source),
        )
        .route(&format!("{project}/clinical"), get(list_clinical))
        .route(
            &format!("{project}/clinical/{{id}}"),
            put(save_clinical).delete(delete_clinical),
        )
        .route(&format!("{project}/scans"), get(crate::scans::list))
        .route(
            &format!("{project}/scans/{{catalog}}"),
            put(crate::scans::save).delete(crate::scans::delete),
        )
        .route("/api/v1/patient-fields", get(crate::clinical::fields))
        .route(
            "/api/v1/patient-data/find",
            post(crate::clinical::find_across),
        )
        .route(
            "/api/v1/patient-data/summary",
            post(crate::clinical::summary_across),
        )
        .route(
            "/api/v1/patient-data/export",
            post(crate::clinical::export_across),
        )
        .route(
            &format!("{project}/patient-data/cells"),
            post(crate::slide_cells::start),
        )
        .route(
            &format!("{project}/patient-data/export"),
            post(crate::clinical::export),
        )
        .route(
            &format!("{project}/patient-data"),
            get(crate::clinical::overview),
        )
        .route(
            &format!("{project}/patient-data/find"),
            post(crate::clinical::find),
        )
        .route(
            &format!("{project}/patient-data/summary"),
            post(crate::clinical::summary),
        )
        .route(
            &format!("{project}/patient-data/patient"),
            post(crate::clinical::patient),
        )
        .route(
            &format!("{project}/patient-data/import"),
            post(crate::clinical::import),
        )
        .route(
            &format!("{project}/patient-data/published"),
            post(crate::clinical::add_published),
        )
        .route(&format!("{project}/display"), put(save_display))
        .route(&format!("{project}/trash"), get(list_trash))
        .route(&format!("{project}/trash/{{entry}}/restore"), post(restore))
        .route(&format!("{project}/relink"), post(relink))
        .route("/api/v1/files", get(list_files))
        .route("/api/v1/audit", get(audit_log))
        .merge(crate::analysis::routes())
        .merge(crate::anatomy::routes())
        .merge(crate::features::routes())
        .merge(crate::worker::routes())
        .merge(crate::parts::routes())
        .merge(crate::steps::routes())
        .merge(crate::governance::routes())
        .merge(crate::phi::routes())
        .merge(crate::catalog::routes())
        .merge(crate::review::routes())
        .merge(crate::workflows::routes())
        .merge(crate::figures::routes())
        .merge(crate::shares::routes())
        .merge(crate::news::routes())
        .merge(crate::reading::routes())
        .merge(crate::findings::routes())
        .merge(crate::carry::routes())
        .merge(crate::regions::routes())
        .merge(crate::dicomweb::routes())
        .merge(crate::idc::routes())
        .merge(crate::access_log::routes())
        .merge(crate::agents::routes())
        // Innermost of the two, and around /mcp's own copy of the API too.
        .layer(axum::middleware::from_fn_with_state(
            server.clone(),
            crate::access_log::record,
        ))
        .layer(axum::middleware::from_fn_with_state(
            server.clone(),
            crate::agents::gate,
        ))
        .layer(axum::middleware::from_fn_with_state(
            server.clone(),
            crate::limits::read_only,
        ))
        .with_state(server)
}

/// The whole server: the API, remote MCP at `/mcp`, the prototype
/// `/slides` routes, the landing and sign-in pages, and the browser build
/// at `/app/` when there is one.
pub fn app(server: Arc<Server>) -> Router {
    use axum::http::HeaderValue;
    use tower_http::set_header::SetResponseHeaderLayer;
    let open = Arc::new(server.cfg.open_slides.clone());
    let web = server.cfg.web_dir.clone();
    let site = server.clone();
    let docs = server.cfg.docs_dir.clone();
    let server_for_layers = server.clone();
    crate::access_log::start_shipping(&server);
    if (server.cfg.limits.idle().is_some() || server.cfg.guests.enabled)
        && let Ok(rt) = tokio::runtime::Handle::try_current()
    {
        let s = server.clone();
        rt.spawn(async move {
            loop {
                s.expire_idle_projects().await;
                s.close_finished_guests().await;
                tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            }
        });
    }
    let mut router = api(server.clone())
        .merge(crate::mcp::routes(server.clone()))
        .merge(
            crate::site::routes(server.clone())
                .merge(crate::home::routes(server.clone()))
                .merge(crate::studies::routes(server.clone()))
                .layer(axum::middleware::from_fn_with_state(
                    server.clone(),
                    crate::access_log::record,
                ))
                .layer(axum::middleware::from_fn_with_state(
                    server.clone(),
                    crate::agents::gate,
                )),
        )
        .merge(crate::openapi::routes(server.clone()))
        .merge(pixels::legacy_routes().with_state(open));
    if let Some(dir) = web {
        router = router.merge(crate::site::app_routes(site, dir));
    }
    if let Some(dir) = docs {
        router = router.merge(crate::site::docs_routes(dir));
    }
    let header = |name: &'static str, value: &'static str| {
        SetResponseHeaderLayer::if_not_present(
            axum::http::HeaderName::from_static(name),
            HeaderValue::from_static(value),
        )
    };
    let limit = server_for_layers.cfg.limits.max_request_bytes();
    router
        .layer(axum::extract::DefaultBodyLimit::max(limit))
        .layer(axum::middleware::from_fn(crate::limits::small_body_first))
        // Requests per caller, counted by the visitor's real address when
        // the server sits behind Cloudflare.
        .layer(axum::middleware::from_fn_with_state(
            server_for_layers.clone(),
            crate::limits::rate_limit,
        ))
        .layer(axum::middleware::from_fn_with_state(
            server_for_layers.clone(),
            crate::limits::real_address,
        ))
        // Before anything else looks at the request.
        .layer(axum::middleware::from_fn_with_state(
            server_for_layers,
            crate::limits::only_through_proxy,
        ))
        // The browser build must not be framed by another site, and
        // nothing is sniffed into a different type.
        .layer(header("x-frame-options", "DENY"))
        .layer(header("x-content-type-options", "nosniff"))
        .layer(header("referrer-policy", "same-origin"))
        // The browser version's wasm (about 9 MB) and JSON shrink a lot;
        // the default predicate leaves images (tiles) and small replies alone.
        .layer(tower_http::compression::CompressionLayer::new())
        .layer(tower_http::trace::TraceLayer::new_for_http())
}
