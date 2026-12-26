//! Settings for a server open to the public, such as a demonstration
//! server: where slides may come from (`[slides]`), and how much each
//! person may store and ask for (`[limits]`).
//!
//! Every limit is off by default, so a lab's own server behaves as before.
//! A public deployment turns them on in `server.toml`; `docs/server.md`
//! ("A public server") has an example.

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderValue, Method, Request, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::error::{ApiError, ApiResult};
use crate::server::Server;
use crate::sync::Locked;

/// Where slides come from (`[slides] sources`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlideSources {
    /// Files in the `--slides` folders (members) or anywhere the server
    /// can read (administrators), and streamed URLs (administrators).
    #[default]
    Files,
    /// Only public datasets: streamed URLs under `allowed_prefixes` or
    /// listed in the server's catalog, for everyone, administrators
    /// included. No server file paths, so nothing new is stored.
    Catalog,
}

/// `[slides]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SlidesConfig {
    pub sources: SlideSources,
    /// With `sources = "catalog"`: URL prefixes slides may also come from,
    /// such as `s3://camelyon-dataset/`.
    pub allowed_prefixes: Vec<String>,
    /// Serve the pixels of public-dataset images (PHI status
    /// `public_source`, from an allowed prefix) to anyone, without signing
    /// in, as `Cache-Control: public` so a CDN can keep them.
    pub public_tiles: bool,
    /// Take datasets whose publisher asks each reader to accept terms: every
    /// person connects their own Hugging Face account and sees only what it
    /// can read ([`crate::personal`]).
    pub own_accounts: bool,
    /// The key that people's tokens are encrypted with in the records: 32
    /// random bytes in base64. Left out, the server makes one in its data
    /// folder. Needed with a shared `[database]`.
    pub account_key_file: Option<std::path::PathBuf>,
}

/// `[guests]`: trying the server without an account.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GuestsConfig {
    /// Show "Try it as a guest": a new account with no password, for one
    /// browser session (or one token). Guests are members like anyone else,
    /// so `[limits]` applies to them; their projects go to a personal
    /// group when `personal_groups` is on.
    pub enabled: bool,
    /// New guests from one address in a day (0: no limit).
    pub per_address_per_day: u32,
    /// New guests in an hour, from everyone (0: no limit).
    pub per_hour: u32,
}

/// `[limits]`. 0 (or false) leaves a limit off.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LimitsConfig {
    /// The largest request body, in MB (default 256).
    pub max_request_mb: u64,
    /// Annotations one person may keep on one slide.
    pub max_features_per_slide: usize,
    /// Points in one annotation's outline.
    pub max_vertices_per_feature: usize,
    /// Annotations (as GeoJSON) one person may keep on the whole server,
    /// in MB.
    pub max_annotation_mb_per_user: u64,
    /// Saved versions of a slide's annotations the history keeps; older
    /// ones are dropped.
    pub max_revisions_per_slide: usize,
    /// Projects one person may own. Administrators are not counted.
    pub max_projects_per_user: usize,
    /// Give everyone a private group of their own (`personal-<login>`) at
    /// first sign-in, for their own projects.
    pub personal_groups: bool,
    /// Delete projects in personal groups after this many days with no
    /// activity (opened, viewed or changed by anyone).
    pub idle_days: u32,
    /// Only server administrators run cell detection and measuring (see
    /// `detection` for the first).
    pub analysis_admins_only: bool,
    /// Requests per caller (`[limits.rate]`).
    pub rate: RateConfig,
    /// Cell detection for everyone, within bounds (`[limits.detection]`),
    /// whatever `analysis_admins_only` says.
    pub detection: Option<DetectionLimits>,
}

/// `[limits.detection]`: how much cell detection there may be. It holds for
/// administrators too, because each run costs the same. 0 leaves a limit off.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DetectionLimits {
    /// The largest region of one run, in mm²: the rectangle around it, which
    /// is what the detector reads.
    pub max_area_mm2: f64,
    /// Runs one person may start in a day (UTC).
    pub runs_per_day: u32,
    /// Runs in a day, from everyone together.
    pub runs_per_day_everyone: u32,
    /// Whole slides too, counted apart (`[limits.detection.whole_slide]`),
    /// on a server that starts machines for them ([`crate::cloud_run`]).
    pub whole_slide: Option<WholeSlideLimits>,
}

/// `[limits.detection.whole_slide]`. 0 leaves a limit off.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WholeSlideLimits {
    /// The most tissue on a slide, in mm². Glass is not looked at.
    pub max_tissue_mm2: f64,
    pub runs_per_day: u32,
    pub runs_per_day_everyone: u32,
}

impl WholeSlideLimits {
    /// Refuse a slide with more tissue than that, or that doesn't say.
    pub fn check_tissue(&self, mm2: Option<f64>) -> Result<(), String> {
        if self.max_tissue_mm2 <= 0.0 {
            return Ok(());
        }
        match mm2 {
            Some(a) if a <= self.max_tissue_mm2 => Ok(()),
            Some(a) => Err(format!(
                "This slide has about {a:.0} mm² of tissue, and at most {} mm² can be done at once here. Draw around the part you want",
                self.max_tissue_mm2
            )),
            None => {
                Err("This slide doesn't say how large it is. Draw around the part you want".into())
            }
        }
    }
}

/// Runs that are counted together, and how many there may be in a day.
#[derive(Clone, Copy)]
pub(crate) struct Runs {
    /// What they are counted as ([`crate::docs::ShortTerm`]). With SQLite the
    /// counts are in memory, and a restart forgets them.
    counted: &'static str,
    /// In words, for one and for several.
    called: [&'static str; 2],
    /// By one person, and by everyone.
    most: [u32; 2],
}

impl DetectionLimits {
    pub(crate) fn runs(&self) -> Runs {
        Runs {
            counted: "detection_runs",
            called: ["cell detection run", "cell detection runs"],
            most: [self.runs_per_day, self.runs_per_day_everyone],
        }
    }
}

impl WholeSlideLimits {
    pub(crate) fn runs(&self) -> Runs {
        Runs {
            counted: "whole_slide_runs",
            called: ["whole-slide run", "whole-slide runs"],
            most: [self.runs_per_day, self.runs_per_day_everyone],
        }
    }
}

/// The pixel size of a slide that doesn't say, in µm. Detectors run at about
/// this size, and on such a slide at its own.
const PIXEL_UM: f64 = 0.5;

impl DetectionLimits {
    /// Refuse a region of `width` by `height` pixels that is too large.
    pub fn check_area(&self, width: f64, height: f64, um: Option<f64>) -> Result<(), String> {
        let um = um.filter(|m| *m > 0.0).unwrap_or(PIXEL_UM);
        let area = width * height * um * um / 1e6;
        // Written so that a region that isn't a number is refused.
        if self.max_area_mm2 <= 0.0 || area <= self.max_area_mm2 {
            return Ok(());
        }
        Err(format!(
            "This area is {area:.1} mm², and cells can be found in at most {} mm² at a time here. Draw a smaller one",
            self.max_area_mm2
        ))
    }
}

/// How long a day's counts are kept: longer than the day they are for.
const RUNS_LAST: Duration = Duration::from_secs(48 * 3600);

impl Server {
    /// The counts of today's runs: the person's, and everyone's.
    fn runs_today(login: &str) -> [String; 2] {
        let day = crate::docs::now_ms().div_euclid(86_400_000);
        [format!("{day} by {login}"), format!("{day}")]
    }

    /// Count one more run of `login`, unless the day's are used up.
    /// Returns the counts, for [`Self::give_run_back`].
    pub(crate) async fn count_run(&self, runs: Runs, login: &str) -> ApiResult<[String; 2]> {
        let ids = Self::runs_today(login);
        let most = runs.most;
        let full = self
            .short_term
            .change_all(runs.counted, &ids, RUNS_LAST, |n: &mut [Option<u32>]| {
                let full = (0..2).find(|&i| most[i] > 0 && n[i].unwrap_or(0) >= most[i]);
                if full.is_none() {
                    n.iter_mut().for_each(|n| *n = Some(n.unwrap_or(0) + 1));
                }
                full
            })
            .await?;
        let why = match full {
            None => return Ok(ids),
            Some(0) if most[0] == 1 => format!(
                "You have used today's {}. There is another after midnight UTC",
                runs.called[0]
            ),
            Some(0) => format!(
                "You have used today's {} {}. You can start more after midnight UTC",
                most[0], runs.called[1]
            ),
            Some(_) => format!(
                "Today's {} on this site are used up. There are more after midnight UTC",
                runs.called[1]
            ),
        };
        Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, why))
    }

    /// Take back a count: nothing ran.
    pub(crate) async fn give_run_back(&self, runs: Runs, ids: &[String; 2]) {
        let back = |n: &mut [Option<u32>]| {
            n.iter_mut()
                .for_each(|n| *n = n.map(|n| n.saturating_sub(1)));
        };
        let done = self.short_term.change_all(runs.counted, ids, None, back);
        if let Err(e) = done.await {
            log::warn!("a detection run that never started still counts: {e}");
        }
    }

    /// How many runs `login` can still start today, if there is a limit.
    pub(crate) async fn runs_left(&self, runs: Runs, login: &str) -> ApiResult<Option<u32>> {
        let mut left = None;
        for (id, most) in Self::runs_today(login).iter().zip(runs.most) {
            if most > 0 {
                let used: u32 = self.short_term.get(runs.counted, id).await?.unwrap_or(0);
                let l = most.saturating_sub(used);
                left = Some(left.map_or(l, |x: u32| x.min(l)));
            }
        }
        Ok(left)
    }
}

/// `[limits.rate]`: requests per caller, a signed-in person by their token
/// and anyone else by address. 0 leaves a class unlimited.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RateConfig {
    /// API calls per second, and how many may come at once.
    pub api_per_sec: u32,
    pub api_burst: u32,
    /// Tiles per second, and how many may come at once.
    pub tiles_per_sec: u32,
    pub tiles_burst: u32,
    /// Remote MCP calls (`POST /mcp`) per minute.
    pub mcp_per_minute: u32,
}

impl LimitsConfig {
    pub fn max_request_bytes(&self) -> usize {
        match self.max_request_mb {
            0 => 256 << 20,
            mb => usize::try_from(mb << 20).unwrap_or(usize::MAX),
        }
    }

    pub fn idle(&self) -> Option<Duration> {
        (self.idle_days > 0).then(|| Duration::from_secs(u64::from(self.idle_days) * 86_400))
    }
}

/// The name of a person's own group.
pub fn personal_group_name(login: &str) -> String {
    format!("personal-{login}")
}

// ---- where a slide may come from ----

impl SlidesConfig {
    /// May a slide come from `uri`? `in_catalog` says whether the
    /// server's catalog lists it. Only asked in catalog mode.
    /// Whether anyone may read this image's pixels (`public_tiles`).
    pub fn is_public(&self, uri: &str, phi: &str) -> bool {
        self.public_tiles
            && phi == patina_core::setup::PUBLIC_SOURCE
            && patina_slide::is_stream_url(uri)
            && !patina_slide::is_account_url(uri)
            && (self.allowed_prefixes.is_empty()
                || self.allowed_prefixes.iter().any(|p| uri.starts_with(p)))
    }

    pub fn allows(&self, uri: &str, in_catalog: bool) -> Result<(), String> {
        if self.sources == SlideSources::Files {
            return Ok(());
        }
        if !patina_slide::is_stream_url(uri) || patina_slide::is_account_url(uri) {
            return Err(
                "This server takes slides from public datasets only, not from files on the server or from datasets that need an account"
                    .into(),
            );
        }
        if in_catalog || self.allowed_prefixes.iter().any(|p| uri.starts_with(p)) {
            Ok(())
        } else {
            Err(format!(
                "This server takes slides from public datasets only, and {uri} is not one of them"
            ))
        }
    }
}

// ---- annotation quotas ----

/// Check one person's annotations on one slide against the limits:
/// `mine` are the features they own after the save.
pub fn check_annotations(cfg: &LimitsConfig, mine: &[&serde_json::Value]) -> Result<(), String> {
    if cfg.max_features_per_slide > 0 && mine.len() > cfg.max_features_per_slide {
        return Err(format!(
            "This server keeps at most {} annotations per person on a slide; this save has {}",
            cfg.max_features_per_slide,
            mine.len()
        ));
    }
    if cfg.max_vertices_per_feature > 0 {
        for f in mine {
            let n = vertices(&f["geometry"]);
            if n > cfg.max_vertices_per_feature {
                return Err(format!(
                    "This server keeps at most {} points in one annotation; one has {n}",
                    cfg.max_vertices_per_feature
                ));
            }
        }
    }
    Ok(())
}

/// Points in a GeoJSON geometry.
fn vertices(g: &serde_json::Value) -> usize {
    fn count(c: &serde_json::Value) -> usize {
        match c {
            serde_json::Value::Array(a) if a.first().is_some_and(serde_json::Value::is_number) => 1,
            serde_json::Value::Array(a) => a.iter().map(count).sum(),
            _ => 0,
        }
    }
    match &g["geometries"] {
        serde_json::Value::Array(gs) => gs.iter().map(vertices).sum(),
        _ => count(&g["coordinates"]),
    }
}

// ---- requests per caller ----

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Class {
    Api,
    Tiles,
    Mcp,
}

struct Bucket {
    tokens: f64,
    at: Instant,
}

/// Token buckets per caller and class.
pub struct RateLimiter {
    cfg: RateConfig,
    buckets: moka::sync::Cache<(Class, String), Arc<Mutex<Bucket>>>,
}

impl RateLimiter {
    pub fn new(cfg: RateConfig) -> Self {
        Self {
            cfg,
            buckets: moka::sync::Cache::builder()
                .max_capacity(100_000)
                .time_to_idle(Duration::from_secs(600))
                .build(),
        }
    }

    /// (tokens per second, bucket size) for a class, or `None` when off.
    fn rate(&self, class: Class) -> Option<(f64, f64)> {
        let c = &self.cfg;
        let (per_sec, burst) = match class {
            Class::Api => (f64::from(c.api_per_sec), c.api_burst),
            Class::Tiles => (f64::from(c.tiles_per_sec), c.tiles_burst),
            Class::Mcp => (f64::from(c.mcp_per_minute) / 60.0, c.mcp_per_minute),
        };
        (per_sec > 0.0).then(|| (per_sec, f64::from(burst.max(1)).max(per_sec)))
    }

    /// Take one request from `key`'s bucket, or say how many seconds to
    /// wait.
    fn take(&self, class: Class, key: String) -> Result<(), u64> {
        let Some((per_sec, size)) = self.rate(class) else {
            return Ok(());
        };
        let b = self.buckets.get_with((class, key), || {
            Arc::new(Mutex::new(Bucket {
                tokens: size,
                at: Instant::now(),
            }))
        });
        let mut b = b.locked();
        let now = Instant::now();
        b.tokens = (b.tokens + now.duration_since(b.at).as_secs_f64() * per_sec).min(size);
        b.at = now;
        if b.tokens >= 1.0 {
            b.tokens -= 1.0;
            Ok(())
        } else {
            Err(((1.0 - b.tokens) / per_sec).ceil().max(1.0) as u64)
        }
    }
}

fn class_of(method: &Method, path: &str) -> Option<Class> {
    if path == "/mcp" {
        (method == Method::POST).then_some(Class::Mcp)
    } else if path.contains("/tiles/") {
        Some(Class::Tiles)
    } else if path.starts_with("/api/") {
        Some(Class::Api)
    } else {
        None
    }
}

/// Who is asking, for the rate limit: a hash of their token or session
/// cookie, else their address.
fn caller_key(req: &Request<Body>) -> String {
    let h = req.headers();
    let secret = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or_else(|| {
            h.get_all(header::COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(';'))
                .map(str::trim)
                .find(|c| c.contains("patina_session="))
                .map(str::to_owned)
        });
    match secret {
        Some(s) => {
            let d = Sha256::digest(s.as_bytes());
            d.iter().take(12).map(|b| format!("{b:02x}")).collect()
        }
        None => req
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip().to_string())
            .unwrap_or_default(),
    }
}

fn too_many(wait: u64) -> Response {
    let mut r = (
        StatusCode::TOO_MANY_REQUESTS,
        axum::Json(serde_json::json!({
            "error": format!("Too many requests; try again in {wait} s"),
        })),
    )
        .into_response();
    if let Ok(v) = HeaderValue::from_str(&wait.to_string()) {
        r.headers_mut().insert(header::RETRY_AFTER, v);
    }
    r
}

/// Middleware: requests per caller (`[limits.rate]`).
pub async fn rate_limit(State(st): State<Arc<Server>>, req: Request<Body>, next: Next) -> Response {
    if let Some(class) = class_of(req.method(), req.uri().path())
        && let Err(wait) = st.rate.take(class, caller_key(&req))
    {
        return too_many(wait);
    }
    next.run(req).await
}

/// The largest body [`small_body_first`] waits for.
const SMALL_BODY: usize = 64 * 1024;

/// Middleware: a small body is read before the request is answered. An
/// answer sent while the body is still on its way (a route that takes none,
/// a caller who is not signed in) makes the HTTP library close the
/// connection, and the client's next request fails on it.
pub async fn small_body_first(req: Request<Body>, next: Next) -> Response {
    let small = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse().ok())
        .is_some_and(|n: usize| (1..=SMALL_BODY).contains(&n));
    if !small {
        return next.run(req).await;
    }
    let (parts, body) = req.into_parts();
    match axum::body::to_bytes(body, SMALL_BODY).await {
        Ok(b) => next.run(Request::from_parts(parts, Body::from(b))).await,
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

// ---- behind Cloudflare ----

/// Middleware, with `[server] trusted_proxy = "cloudflare"`: a request
/// that reaches the server from this computer (through `cloudflared`)
/// carries the visitor's address in `CF-Connecting-IP`; use it as the
/// caller's address, so per-address limits count visitors rather than the
/// tunnel. Requests from anywhere else keep their own address.
pub async fn real_address(
    State(st): State<Arc<Server>>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    if st.config().trusted_proxy.as_deref() == Some("cloudflare") {
        let from_here = req
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .is_none_or(|c| c.0.ip().is_loopback());
        let visitor = req
            .headers()
            .get("cf-connecting-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<IpAddr>().ok());
        if from_here && let Some(ip) = visitor {
            req.extensions_mut()
                .insert(ConnectInfo(SocketAddr::new(ip, 0)));
        }
    }
    next.run(req).await
}

/// The header holding the secret that `trusted_proxy = "worker"` asks for.
pub const PROXY_SECRET: &str = "x-patina-proxy-secret";
/// The header holding the visitor's address, from the site in front.
/// Cloudflare sets `CF-Connecting-IP` itself on what a Worker sends, so the
/// visitor's address needs a name of its own.
pub const PROXY_VISITOR: &str = "x-patina-visitor";

/// The shortest secret accepted, in characters.
const SHORTEST: usize = 32;

/// The secret in the first line of `file`.
pub(crate) fn secret_in(file: &std::path::Path) -> Result<String, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let secret = text.lines().next().unwrap_or_default().trim();
    if secret.chars().count() < SHORTEST {
        return Err(format!(
            "{}: the secret needs at least {SHORTEST} characters",
            file.display()
        ));
    }
    Ok(secret.to_owned())
}

/// The secret that shows a request came through the site in front of the
/// server, with `[server] trusted_proxy = "worker"`. The server's own
/// address is then of no use to anyone who finds it, and cannot be used to
/// go around the site and its limits. Kept as its SHA-256, so comparing
/// takes the same time however much of a guess is right.
pub struct ProxySecret([u8; 32]);

impl ProxySecret {
    fn hash(s: &[u8]) -> [u8; 32] {
        use sha2::Digest;
        sha2::Sha256::digest(s).into()
    }

    /// The secret the settings ask for, or what is wrong with them: a
    /// server that should be closed must not start open.
    pub fn from_config(cfg: &crate::Config) -> Result<Option<Self>, String> {
        let file = match (cfg.trusted_proxy.as_deref(), &cfg.proxy_secret_file) {
            (None | Some("cloudflare"), None) => return Ok(None),
            (Some("worker"), Some(f)) => f,
            (Some("worker"), None) => {
                return Err("trusted_proxy = \"worker\" needs proxy_secret_file".into());
            }
            (None | Some("cloudflare"), Some(_)) => {
                return Err("proxy_secret_file needs trusted_proxy = \"worker\"".into());
            }
            (Some(p), _) => {
                return Err(format!("trusted_proxy {p:?}: use cloudflare or worker"));
            }
        };
        Ok(Some(Self(Self::hash(secret_in(file)?.as_bytes()))))
    }
}

/// Middleware, with `[server] trusted_proxy = "worker"`: refuse a request
/// without the site's secret, and take the visitor's address from it.
pub async fn only_through_proxy(
    State(st): State<Arc<Server>>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    if let Some(secret) = &st.proxy {
        let given = req.headers_mut().remove(PROXY_SECRET);
        if given.is_none_or(|g| ProxySecret::hash(g.as_bytes()) != secret.0) {
            return (StatusCode::FORBIDDEN, "This address is not open.\n").into_response();
        }
        let visitor = req
            .headers()
            .get(PROXY_VISITOR)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<IpAddr>().ok());
        if let Some(ip) = visitor {
            req.extensions_mut()
                .insert(ConnectInfo(SocketAddr::new(ip, 0)));
        }
    }
    next.run(req).await
}

// ---- read-only ----

/// Middleware, with `[server] read_only = true`: refuse every change
/// except signing in and out, with the reason.
pub async fn read_only(State(st): State<Arc<Server>>, req: Request<Body>, next: Next) -> Response {
    let changes = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    let path = req.uri().path();
    let sign_in = path.starts_with("/api/v1/auth/") || path == "/api/v1/terms/accept";
    // Finding slides and drawing a region are POSTs only because what is
    // asked for is a body.
    let read = *req.method() == Method::POST
        && (path.ends_with("/slides/query")
            || (path.contains("/slides/") && path.ends_with("/region")));
    if st.config().read_only && changes && path.starts_with("/api/") && !sign_in && !read {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(serde_json::json!({
                "error": "This server is read-only for now: you can look, but not change anything",
            })),
        )
            .into_response();
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalog_mode_takes_only_public_urls() {
        let cfg = SlidesConfig {
            sources: SlideSources::Catalog,
            allowed_prefixes: vec!["s3://camelyon-dataset/".into()],
            ..Default::default()
        };
        assert!(
            cfg.allows("s3://camelyon-dataset/CAMELYON16/a.tif", false)
                .is_ok()
        );
        assert!(cfg.allows("s3://tcga-2-open/x.svs", true).is_ok());
        assert!(cfg.allows("s3://someone-else/x.svs", false).is_err());
        assert!(cfg.allows("/srv/slides/a.svs", true).is_err());
        assert!(
            SlidesConfig::default()
                .allows("/srv/slides/a.svs", false)
                .is_ok()
        );
    }

    #[test]
    fn only_public_dataset_images_are_public() {
        let mut c = SlidesConfig {
            sources: SlideSources::Catalog,
            allowed_prefixes: vec!["s3://camelyon-dataset/".into()],
            public_tiles: true,
            ..Default::default()
        };
        let open = "s3://camelyon-dataset/CAMELYON16/images/normal_001.tif";
        assert!(c.is_public(open, "public_source"));
        // Checked and flagged, or never marked a public source.
        assert!(!c.is_public(open, "flagged"));
        assert!(!c.is_public(open, "no_findings"));
        // Outside the allowed prefixes, or a file on the server.
        assert!(!c.is_public("s3://someone-else/a.svs", "public_source"));
        assert!(!c.is_public("/data/slides/a.svs", "public_source"));
        // Read with one person's own account, whatever the settings allow.
        let gated = "hf://datasets/a/b@0123456789012345678901234567890123456789/a.tif";
        c.allowed_prefixes = vec!["hf://".into(), "s3://camelyon-dataset/".into()];
        assert!(!c.is_public(gated, "public_source"));
        assert!(c.allows(gated, true).is_err());
        c.public_tiles = false;
        assert!(!c.is_public(open, "public_source"));
    }

    #[test]
    fn vertices_are_counted_in_every_geometry() {
        assert_eq!(
            vertices(&json!({"type": "Point", "coordinates": [1, 2]})),
            1
        );
        let square = json!({"type": "Polygon",
            "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]]});
        assert_eq!(vertices(&square), 5);
        let both = json!({"type": "GeometryCollection", "geometries": [square, square]});
        assert_eq!(vertices(&both), 10);
        let cfg = LimitsConfig {
            max_vertices_per_feature: 4,
            ..Default::default()
        };
        let f = json!({"geometry": square});
        assert!(check_annotations(&cfg, &[&f]).is_err());
    }

    #[test]
    fn a_bucket_refills_at_its_rate() {
        let r = RateLimiter::new(RateConfig {
            api_per_sec: 1,
            api_burst: 2,
            ..Default::default()
        });
        assert!(r.take(Class::Api, "a".into()).is_ok());
        assert!(r.take(Class::Api, "a".into()).is_ok());
        assert_eq!(r.take(Class::Api, "a".into()), Err(1));
        // Someone else has their own bucket, and tiles are not limited.
        assert!(r.take(Class::Api, "b".into()).is_ok());
        assert!(r.take(Class::Tiles, "a".into()).is_ok());
    }
}
