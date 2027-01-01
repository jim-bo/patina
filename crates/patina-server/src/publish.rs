//! `patina-server publish-static`: a read-only snapshot of chosen projects,
//! for a view-only site that runs without this server (the Cloudflare
//! view-only plan, step V1).
//!
//! The snapshot is made by asking this server's own `/api/v1` routes, in
//! process, for every response a visitor's viewer could need, so its paths
//! and response shapes are the live server's by construction. Each response
//! is stored once, by content hash, and a manifest maps request paths to
//! those files:
//!
//! ```text
//! OUT/blobs/<sha256>            a response body
//! OUT/manifests/<version>.json  path -> blob, content type, status
//! OUT/current.json              which manifest is live (written last)
//! ```
//!
//! Copy `OUT` to an R2 bucket (`rclone sync`, `wrangler r2 object put`);
//! a new publish adds blobs and a manifest, then switches `current.json`,
//! so the previous version keeps working until it is removed.
//!
//! With `--tiles`, the images' tiles are rendered too, by the same server
//! code that answers `/api/v1/images/{id}/tiles/...`, and written to
//! `OUT/tiles/<image>/<level>/<col>/<row>`, where the view-only Worker
//! looks for them. A server re-tiles every slide to its own 512-pixel grid
//! and re-encodes it, so a file's own JPEG tiles cannot simply be passed
//! through; rendering ahead is what makes the site fast without a server.
//! Tiles already in `OUT` are kept, so a run can be resumed.
//!
//! Only images that cannot hold patient data are published: streamed
//! public-dataset images marked `public_source` (under the server's
//! `[slides] allowed_prefixes`, when it has any), and Patina's generated
//! slides. A project holding any other slide is refused, not trimmed.
//! Slide files are never copied; tiles are not part of the snapshot.

use patina_core::DetectionPart;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

use crate::Server;
use crate::auth;

pub const USAGE: &str =
    "Usage: patina-server --data DIR publish-static --out DIR --project ID... [options]

Writes a read-only snapshot of the projects named, for a view-only site
(docs/view-only.md). Only public-dataset images (PHI state public_source)
and Patina's generated slides may be published; a project with any other
slide is refused. Slide files are never copied.

Options:
  --out DIR          where to write blobs/, manifests/ and current.json; an
                     earlier snapshot there is kept, and blobs are shared
  --project ID       a project to publish (repeatable)
  --catalog ID       a Data catalog entry to show (repeatable)
  --as LOGIN         the administrator to read as (default: the first one)
  --associated all   also publish label and macro images (default: only
                     each image's thumbnail, since labels can carry names)
  --version NAME     the snapshot's version (default: the time, UTC)
  --tiles            also render the images' tiles into OUT/tiles/
  --tile-levels N    only the N coarsest pyramid levels (default: all)
  --multichannel-levels N|all
                     for multichannel images, the N coarsest levels instead
                     of --tile-levels (default: --tile-levels, at most 5);
                     all renders every level, so no visitor waits for a
                     tile server to make one
  --max-tiles N      refuse to render more than N tiles in one run
                     (default 200000; 0 for no limit)
  --jobs N           tiles rendered at once (default: the number of cores)

Multichannel (multiplex) images are rendered as view tiles, one file per
channel (the browser fetches channels one by one), and only their 5
coarsest levels unless --multichannel-levels says otherwise: deeper tiles
come from a tile server, which takes a few seconds for each tile no one
has viewed yet.";

/// What to publish.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub out: PathBuf,
    pub projects: Vec<String>,
    pub catalog: Vec<String>,
    pub login: Option<String>,
    pub all_associated: bool,
    pub version: Option<String>,
    /// Render tiles into `OUT/tiles/`.
    pub tiles: bool,
    /// Only this many of the coarsest levels.
    pub tile_levels: Option<usize>,
    /// For multichannel images, this many of the coarsest levels instead
    /// of `tile_levels` (`usize::MAX` for all). Unset: `tile_levels`, but
    /// at most [`MULTICHANNEL_LEVELS`].
    pub multichannel_levels: Option<usize>,
    /// Refuse a run with more tiles than this (0: no limit).
    pub max_tiles: u64,
    /// Tiles rendered at once (0: one per core).
    pub jobs: usize,
}

/// Levels of a multichannel image rendered at most: each holds a file per
/// channel, so deep levels multiply fast.
pub const MULTICHANNEL_LEVELS: usize = 5;

/// The default `--max-tiles`.
pub const MAX_TILES: u64 = 200_000;

/// One published response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// `blobs/<sha256>` under the snapshot folder.
    pub blob: String,
    pub content_type: String,
    pub bytes: u64,
    /// Left out for 200.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
}

/// A snapshot: request path (with any query) to response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    /// Bumped when the layout changes, so a Worker can refuse what it
    /// does not understand.
    pub format: u32,
    pub version: String,
    pub created_at: String,
    /// The Patina version that wrote it.
    pub patina: String,
    pub server_name: String,
    pub projects: Vec<String>,
    pub images: Vec<String>,
    /// Each image's slide URI (public datasets only), for the tile server
    /// behind the site (`tiles-only`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub image_uris: BTreeMap<String, String>,
    pub catalog: Vec<String>,
    pub routes: BTreeMap<String, Entry>,
    /// Images whose tiles are under `tiles/`: how many tiles, and which
    /// levels (left out when no tiles were rendered).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tiles: BTreeMap<String, TileSet>,
}

/// Rendered tiles of one image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileSet {
    /// Levels rendered, finest first.
    pub levels: Vec<u32>,
    pub count: u64,
}

pub const FORMAT: u32 = 1;

/// Whether an image may be published: it can hold no patient data.
pub fn publishable(uri: &str, phi: &str, allowed_prefixes: &[String]) -> bool {
    if uri.starts_with("patina:") {
        // Generated by Patina; no patient behind it.
        return true;
    }
    phi == patina_core::setup::PUBLIC_SOURCE
        && patina_slide::is_stream_url(uri)
        && !patina_slide::is_account_url(uri)
        && !patina_slide::is_aspera_url(uri)
        && (allowed_prefixes.is_empty() || allowed_prefixes.iter().any(|p| uri.starts_with(p)))
}

/// A token for the publishing administrator, revoked when dropped.
struct Token<'a> {
    server: &'a Server,
    token: String,
}

impl Drop for Token<'_> {
    fn drop(&mut self) {
        let _ = crate::sync::wait(self.server.db.revoke_token(&auth::token_hash(&self.token)));
    }
}

struct Publisher<'a> {
    router: Router,
    token: String,
    out: &'a Path,
    routes: BTreeMap<String, Entry>,
}

impl Publisher<'_> {
    async fn fetch(&self, path: &str) -> Result<(StatusCode, String, Vec<u8>), String> {
        let req = Request::get(path)
            .header(header::AUTHORIZATION, format!("Bearer {}", self.token))
            .body(Body::empty())
            .map_err(|e| e.to_string())?;
        let res = self
            .router
            .clone()
            .oneshot(req)
            .await
            .map_err(|e| format!("{path}: {e}"))?;
        let status = res.status();
        let ctype = res
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .map_err(|e| format!("{path}: {e}"))?;
        Ok((status, ctype, body.to_vec()))
    }

    /// GET `path`; it must answer 200.
    async fn json(&self, path: &str) -> Result<Value, String> {
        let (status, _, body) = self.fetch(path).await?;
        if status != StatusCode::OK {
            return Err(format!(
                "{path}: {status} {}",
                String::from_utf8_lossy(&body)
            ));
        }
        serde_json::from_slice(&body).map_err(|e| format!("{path}: {e}"))
    }

    fn put(
        &mut self,
        path: &str,
        status: StatusCode,
        ctype: &str,
        body: &[u8],
    ) -> Result<(), String> {
        let hash: String = Sha256::digest(body)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let blob = format!("blobs/{hash}");
        let file = self.out.join(&blob);
        if !file.exists() {
            write_atomic(&file, body)?;
        }
        self.routes.insert(
            path.to_owned(),
            Entry {
                blob,
                content_type: ctype.to_owned(),
                bytes: body.len() as u64,
                status: (status != StatusCode::OK).then_some(status.as_u16()),
            },
        );
        Ok(())
    }

    fn put_json(&mut self, path: &str, v: &Value) -> Result<(), String> {
        let body = serde_json::to_vec(v).map_err(|e| e.to_string())?;
        self.put(path, StatusCode::OK, "application/json", &body)
    }

    /// Publish `path` as the server answers it. `optional`: a 404 is left
    /// out rather than failing the run. 204 (nothing yet) is kept.
    async fn copy(&mut self, path: &str, optional: bool) -> Result<(), String> {
        let (status, ctype, body) = self.fetch(path).await?;
        match status {
            StatusCode::OK | StatusCode::NO_CONTENT => self.put(path, status, &ctype, &body),
            StatusCode::NOT_FOUND if optional => Ok(()),
            _ => Err(format!(
                "{path}: {status} {}",
                String::from_utf8_lossy(&body)
            )),
        }
    }
}

fn write_atomic(file: &Path, body: &[u8]) -> Result<(), String> {
    let dir = file.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = file.with_extension("part");
    std::fs::write(&tmp, body).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, file).map_err(|e| format!("{}: {e}", file.display()))
}

/// What a visitor's access to a published project looks like: a member of
/// a read-only group, who may view it and nothing else.
fn anonymous_access(access: &Value) -> Value {
    json!({
        "user": "",
        "owner": access.get("owner").cloned().unwrap_or(Value::Null),
        "group": access.get("group").cloned().unwrap_or(Value::Null),
        "level": "read-only",
        "role": "member",
        "admin": false,
    })
}

fn anonymous_project(mut p: Value) -> Value {
    if let Some(a) = p.get("access") {
        p["access"] = anonymous_access(a);
    }
    if let Some(o) = p.as_object_mut() {
        // A snapshot never expires the way a personal project does.
        o.remove("expires_at");
    }
    p
}

fn version_now() -> String {
    crate::db::now()
        .chars()
        .take(19)
        .filter(|c| c.is_ascii_digit() || *c == 'T')
        .collect::<String>()
        + "Z"
}

/// Write the snapshot. Returns its manifest.
pub fn publish(server: Arc<Server>, opts: &Options) -> Result<Manifest, String> {
    if opts.projects.is_empty() {
        return Err("name at least one --project to publish".into());
    }
    let version = opts.version.clone().unwrap_or_else(version_now);
    if version.is_empty()
        || !version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!("--version {version}: use letters, digits, - _ ."));
    }
    let manifest_rel = format!("manifests/{version}.json");
    if opts.out.join(&manifest_rel).exists() {
        return Err(format!(
            "version {version} is already published in {}",
            opts.out.display()
        ));
    }

    // Check every slide before reading anything.
    let allowed = &server.config().slides.allowed_prefixes;
    let mut images: BTreeSet<String> = BTreeSet::new();
    let mut image_uris: BTreeMap<String, String> = BTreeMap::new();
    let mut checked: BTreeSet<(String, String)> = BTreeSet::new();
    let mut refused = Vec::new();
    for p in &opts.projects {
        crate::sync::wait(server.db.project(p))
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no project {p}"))?;
        for (slide, image) in
            crate::sync::wait(server.db.image_links(p)).map_err(|e| e.to_string())?
        {
            let row = crate::sync::wait(server.db.image(&image))
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("project {p} slide {slide}: image {image} is missing"))?;
            if publishable(&row.uri, &row.phi, allowed) {
                image_uris.insert(image.clone(), row.uri.clone());
                images.insert(image);
                checked.insert((p.clone(), slide));
            } else {
                refused.push(format!("  {p}/{slide}: {} ({})", row.uri, row.phi));
            }
        }
    }
    if !refused.is_empty() {
        return Err(format!(
            "Only public-dataset images (PHI state public_source) can be published. These slides are not:\n{}",
            refused.join("\n")
        ));
    }

    let user = match &opts.login {
        Some(l) => crate::sync::wait(server.db.user_by_login(l)).map_err(|e| e.to_string())?,
        None => crate::sync::wait(server.db.list_users())
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|u| u.admin && !u.disabled)
            .ok_or("no administrator to publish as; add one with `user add LOGIN --admin`")?,
    };
    if !user.admin {
        return Err(format!("{} is not an administrator", user.login));
    }
    let token = Token {
        server: &server,
        token: auth::new_token().map_err(|e| e.to_string())?,
    };
    crate::sync::wait(server.db.add_token(
        user.id,
        &auth::token_hash(&token.token),
        "publish-static",
    ))
    .map_err(|e| e.to_string())?;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let mut publisher = Publisher {
        router: rt.block_on(async { crate::server::api(server.clone()) }),
        token: token.token.clone(),
        out: &opts.out,
        routes: BTreeMap::new(),
    };
    rt.block_on(publish_routes(
        &server,
        &mut publisher,
        opts,
        &images,
        &checked,
    ))?;
    let tiles = if opts.tiles {
        rt.block_on(render_tiles(&publisher, opts, &images))?
    } else {
        BTreeMap::new()
    };
    drop(token);

    let manifest = Manifest {
        format: FORMAT,
        version: version.clone(),
        created_at: crate::db::now(),
        patina: env!("CARGO_PKG_VERSION").into(),
        server_name: server.config().name.clone(),
        projects: opts.projects.clone(),
        images: images.into_iter().collect(),
        image_uris,
        catalog: opts.catalog.clone(),
        routes: publisher.routes,
        tiles,
    };
    let body = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    write_atomic(&opts.out.join(&manifest_rel), &body)?;
    let current = json!({"format": FORMAT, "version": version, "manifest": manifest_rel});
    write_atomic(
        &opts.out.join("current.json"),
        &serde_json::to_vec_pretty(&current).map_err(|e| e.to_string())?,
    )?;
    Ok(manifest)
}

async fn publish_routes(
    server: &Server,
    p: &mut Publisher<'_>,
    opts: &Options,
    images: &BTreeSet<String>,
    checked: &BTreeSet<(String, String)>,
) -> Result<(), String> {
    // Every slide the snapshot lists must be one checked above: a slide
    // with no image link would otherwise slip through.
    let mut slide_lists = BTreeMap::new();
    for id in &opts.projects {
        let slides = p.json(&format!("/api/v1/projects/{id}/slides")).await?;
        for s in slides.as_array().into_iter().flatten() {
            let sid = s["id"].as_str().unwrap_or_default();
            if !checked.contains(&(id.clone(), sid.to_owned())) {
                return Err(format!(
                    "project {id} slide {sid} has no image whose PHI state could be checked; not publishing"
                ));
            }
        }
        slide_lists.insert(id.clone(), slides);
    }

    // The server, as a view-only site.
    let mut info = p.json("/api/v1/server").await?;
    info["sign_in"] = json!([]);
    info["providers"] = json!([]);
    info["read_only"] = json!(true);
    info["anonymous"] = json!(true);
    if let Some(o) = info.as_object_mut() {
        o.remove("terms");
    }
    p.put_json("/api/v1/server", &info)?;

    // The project list holds the published projects only.
    let chosen: BTreeSet<&str> = opts.projects.iter().map(String::as_str).collect();
    let all = p.json("/api/v1/projects").await?;
    let list: Vec<Value> = all
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["id"].as_str().is_some_and(|id| chosen.contains(id)))
        .cloned()
        .map(anonymous_project)
        .collect();
    p.put_json("/api/v1/projects", &Value::Array(list))?;

    for id in &opts.projects {
        let base = format!("/api/v1/projects/{id}");
        let project = p.json(&base).await?;
        p.put_json(&base, &anonymous_project(project))?;
        let access = p.json(&format!("{base}/access")).await?;
        p.put_json(&format!("{base}/access"), &anonymous_access(&access))?;
        for part in ["datasets", "tags", "phi"] {
            p.copy(&format!("{base}/{part}"), false).await?;
        }
        let slides = slide_lists[id].clone();
        p.put_json(&format!("{base}/slides"), &slides)?;
        // Before the records, which say whether a slide has one: the server
        // makes a missing thumbnail when asked for it.
        for s in slides.as_array().into_iter().flatten() {
            if let Some(sid) = s["id"].as_str() {
                p.copy(&format!("{base}/slides/{sid}/thumbnail"), true)
                    .await?;
            }
        }
        // Findings, without who made them.
        let mut found = p.json(&format!("{base}/findings")).await?;
        found["can_add"] = false.into();
        found["can_carry"] = false.into();
        for f in found["findings"].as_array_mut().into_iter().flatten() {
            f["owner"] = "".into();
            f["editable"] = false.into();
        }
        p.put_json(&format!("{base}/findings"), &found)?;
        // Every slide's full record; clients filter it themselves here.
        p.copy(&format!("{base}/slides/query"), false).await?;
        for s in slides.as_array().into_iter().flatten() {
            let Some(sid) = s["id"].as_str() else {
                continue;
            };
            let sb = format!("{base}/slides/{sid}");
            p.copy(&sb, false).await?;
            for part in ["info", "display", "annotations", "detections"] {
                p.copy(&format!("{sb}/{part}"), false).await?;
            }
            // The compact forms the browser asks for: the whole set, and
            // outlines first with the measurements apart.
            for part in [
                DetectionPart::All,
                DetectionPart::Outlines,
                DetectionPart::Values,
            ] {
                p.copy(&format!("{sb}/detections?{}", part.query()), false)
                    .await?;
            }
            density_preview(p, &sb).await?;
        }
    }

    for image in images {
        let base = format!("/api/v1/images/{image}");
        let info = p.json(&format!("{base}/info")).await?;
        p.put_json(&format!("{base}/info"), &info)?;
        // Channel ranges, so the viewer need not read raw pixels for them.
        if info["channels"].get("Multi").is_some() {
            p.copy(&format!("{base}/stats"), true).await?;
        }
        for name in info["associated"].as_array().into_iter().flatten() {
            let Some(name) = name.as_str() else { continue };
            if opts.all_associated || name == "thumbnail" {
                p.copy(&format!("{base}/associated/{name}"), true).await?;
            }
        }
    }

    if !opts.catalog.is_empty() {
        let mut entries = Vec::new();
        for id in &opts.catalog {
            entries.push(server.catalog_entry(id).map_err(|e| e.message)?);
            p.copy(&format!("/api/v1/catalog/{id}"), false).await?;
            p.copy(&format!("/api/v1/catalog/{id}/slides"), false)
                .await?;
        }
        // Search over the entries on show; the site answers a query from
        // these entries alone.
        p.put_json(
            "/api/v1/catalog",
            &patina_catalog::api::search_json(&entries, ""),
        )?;
    }
    Ok(())
}

/// Cells across the long side of a detection density preview.
const DENSITY_CELLS: f64 = 200.0;

/// A small picture of where a slide's detections are, for the phone quick
/// look, which cannot load a whole detections file (ORION's is ~100 MB):
/// `{slide}/detections/density` holds counts on a grid of `cell` level-0
/// pixels, `cols` across, row by row, and the total and classes. Left out
/// when the slide has no detections.
async fn density_preview(p: &mut Publisher<'_>, slide: &str) -> Result<(), String> {
    let (status, _, body) = p.fetch(&format!("{slide}/detections")).await?;
    if status != StatusCode::OK || body.is_empty() {
        return Ok(());
    }
    let dets = patina_core::detection::Detections::decode(&body)?;
    if dets.is_empty() {
        return Ok(());
    }
    let info = p.json(&format!("{slide}/info")).await?;
    let (mut w, mut h) = (
        info["levels"][0]["width"].as_f64().unwrap_or(0.0),
        info["levels"][0]["height"].as_f64().unwrap_or(0.0),
    );
    if w <= 0.0 || h <= 0.0 {
        for i in 0..dets.len() {
            let b = dets.bounds(i);
            w = w.max(f64::from(b[2]));
            h = h.max(f64::from(b[3]));
        }
    }
    let v = density_json(&dets, w, h);
    p.put_json(&format!("{slide}/detections/density"), &v)
}

fn density_json(dets: &patina_core::detection::Detections, w: f64, h: f64) -> Value {
    let cell = (w.max(h) / DENSITY_CELLS).ceil().max(1.0);
    let cols = (w / cell).ceil().max(1.0) as usize;
    let rows = (h / cell).ceil().max(1.0) as usize;
    let mut counts = vec![0u32; cols * rows];
    for i in 0..dets.len() {
        let [x, y] = dets.centroid(i);
        let c = (f64::from(x) / cell).floor();
        let r = (f64::from(y) / cell).floor();
        if c < 0.0 || r < 0.0 || c >= cols as f64 || r >= rows as f64 {
            continue;
        }
        counts[r as usize * cols + c as usize] += 1;
    }
    let classes: Vec<Value> = dets
        .class_counts()
        .into_iter()
        .map(|(name, n)| json!([name, n]))
        .collect();
    json!({
        "count": dets.len(),
        "cell": cell,
        "cols": cols,
        "rows": rows,
        "counts": counts,
        "classes": classes,
    })
}

/// One level of an image to render: image, level, tiles across and down,
/// and one entry per file of each tile (a channel for multichannel images).
type PlannedLevel = (String, u32, u64, u64, Vec<Option<u32>>);

/// Render every tile of the RGB images (or of their coarsest levels)
/// through the server's own tile route, into `OUT/tiles/`.
async fn render_tiles(
    p: &Publisher<'_>,
    opts: &Options,
    images: &BTreeSet<String>,
) -> Result<BTreeMap<String, TileSet>, String> {
    // Plan first, so a run that is too big stops before any work.
    // (image, level, across, down, channels): channels holds one entry per
    // file of each tile, a channel number for multichannel images.
    let mut plan: Vec<PlannedLevel> = Vec::new();
    let mut sets = BTreeMap::new();
    for image in images {
        let info: patina_core::SlideInfo =
            serde_json::from_value(p.json(&format!("/api/v1/images/{image}/info")).await?)
                .map_err(|e| format!("image {image}: {e}"))?;
        let n = info.levels.len();
        let (levels, channels) = match &info.channels {
            patina_core::Channels::Rgb => (opts.tile_levels.unwrap_or(n), vec![None]),
            patina_core::Channels::Multi { channels, .. } => (
                // Their own limit, when given, instead of --tile-levels.
                opts.multichannel_levels
                    .unwrap_or_else(|| opts.tile_levels.unwrap_or(n).min(MULTICHANNEL_LEVELS))
                    .min(n),
                (0..channels.len() as u32).map(Some).collect(),
            ),
        };
        let first = n - levels.min(n);
        let ts = u64::from(info.tile_size.max(1));
        let mut set = TileSet {
            levels: Vec::new(),
            count: 0,
        };
        for (level, l) in info.levels.iter().enumerate().skip(first) {
            let (across, down) = (l.width.div_ceil(ts), l.height.div_ceil(ts));
            set.levels.push(level as u32);
            set.count += across * down * channels.len() as u64;
            plan.push((image.clone(), level as u32, across, down, channels.clone()));
        }
        sets.insert(image.clone(), set);
    }
    let total: u64 = sets.values().map(|s: &TileSet| s.count).sum();
    if opts.max_tiles > 0 && total > opts.max_tiles {
        return Err(format!(
            "--tiles would render {total} tiles, more than --max-tiles {}. Raise it, or render fewer levels with --tile-levels",
            opts.max_tiles
        ));
    }
    let jobs = if opts.jobs > 0 {
        opts.jobs
    } else {
        std::thread::available_parallelism().map_or(4, |n| n.get())
    };
    let limit = Arc::new(tokio::sync::Semaphore::new(jobs));
    let mut set = tokio::task::JoinSet::new();
    let mut done = 0u64;
    let mut rendered = 0u64;
    for (image, level, across, down, channels) in plan {
        for row in 0..down {
            for col in 0..across {
                for channel in &channels {
                    // As the view-only Worker names them in R2.
                    let (rel, query) = match channel {
                        None => (format!("tiles/{image}/{level}/{col}/{row}"), String::new()),
                        Some(c) => (
                            format!("tiles/{image}/{level}/{col}/{row}.c{c}.view"),
                            format!("?c={c}&enc=view"),
                        ),
                    };
                    let file = p.out.join(&rel);
                    if file.exists() {
                        done += 1;
                        continue;
                    }
                    let permit = limit
                        .clone()
                        .acquire_owned()
                        .await
                        .map_err(|e| e.to_string())?;
                    let router = p.router.clone();
                    let token = p.token.clone();
                    let path = format!("/api/v1/images/{image}/tiles/{level}/{col}/{row}{query}");
                    set.spawn(async move {
                        let _permit = permit;
                        let req = Request::get(&path)
                            .header(header::AUTHORIZATION, format!("Bearer {token}"))
                            .body(Body::empty())
                            .map_err(|e| e.to_string())?;
                        let res = router
                            .oneshot(req)
                            .await
                            .map_err(|e| format!("{path}: {e}"))?;
                        let status = res.status();
                        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
                            .await
                            .map_err(|e| format!("{path}: {e}"))?;
                        if status != StatusCode::OK {
                            return Err(format!(
                                "{path}: {status} {}",
                                String::from_utf8_lossy(&body)
                            ));
                        }
                        write_atomic(&file, &body)
                    });
                    // Collect as we go, so errors stop the run early.
                    while set.len() >= jobs * 2 {
                        if let Some(r) = set.join_next().await {
                            r.map_err(|e| e.to_string())??;
                            rendered += 1;
                        }
                    }
                }
            }
        }
    }
    while let Some(r) = set.join_next().await {
        r.map_err(|e| e.to_string())??;
        rendered += 1;
    }
    if total > 0 {
        println!("Tiles: {rendered} rendered, {done} already there");
    }
    Ok(sets)
}

/// `publish-static ARGS...`
pub fn main(server: Arc<Server>, args: &[String]) -> Result<(), String> {
    let mut o = Options {
        max_tiles: MAX_TILES,
        ..Options::default()
    };
    let number = |n: &str, v: String| -> Result<u64, String> {
        v.parse()
            .map_err(|_| format!("{n} needs a number, not {v}"))
    };
    let mut out = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |n: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{n} needs a value"))
        };
        match a.as_str() {
            "--out" => out = Some(PathBuf::from(value("--out")?)),
            "--project" => o.projects.push(value("--project")?),
            "--catalog" => o.catalog.push(value("--catalog")?),
            "--as" => o.login = Some(value("--as")?),
            "--version" => o.version = Some(value("--version")?),
            "--tiles" => o.tiles = true,
            "--tile-levels" => {
                o.tile_levels = Some(number("--tile-levels", value("--tile-levels")?)? as usize)
            }
            "--multichannel-levels" => {
                o.multichannel_levels = Some(match value("--multichannel-levels")?.as_str() {
                    "all" => usize::MAX,
                    v => number("--multichannel-levels", v.to_owned())? as usize,
                })
            }
            "--max-tiles" => o.max_tiles = number("--max-tiles", value("--max-tiles")?)?,
            "--jobs" => o.jobs = number("--jobs", value("--jobs")?)? as usize,
            "--associated" => match value("--associated")?.as_str() {
                "all" => o.all_associated = true,
                "thumbnail" => o.all_associated = false,
                v => return Err(format!("--associated takes all or thumbnail, not {v}")),
            },
            _ => return Err(format!("unknown argument {a}\n\n{USAGE}")),
        }
    }
    o.out = out.ok_or_else(|| format!("--out is needed\n\n{USAGE}"))?;
    let m = publish(server, &o)?;
    let bytes: u64 = m.routes.values().map(|e| e.bytes).sum();
    println!(
        "Published {} ({} projects, {} images, {} responses, {} KB) to {}",
        m.version,
        m.projects.len(),
        m.images.len(),
        m.routes.len(),
        bytes / 1024,
        o.out.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_core::detection::{Detection, Detections};

    fn square(x: f32, y: f32) -> Vec<[f32; 2]> {
        vec![
            [x - 1.0, y - 1.0],
            [x + 1.0, y - 1.0],
            [x + 1.0, y + 1.0],
            [x - 1.0, y + 1.0],
        ]
    }

    #[test]
    fn density_counts_cells_on_a_grid() {
        let mut d = Detections::new();
        let rows = [(10.0, 10.0, "T"), (15.0, 12.0, "T"), (390.0, 190.0, "")]
            .into_iter()
            .enumerate()
            .map(|(i, (x, y, c))| {
                let det = Detection {
                    id: i as u64,
                    nucleus: square(x, y),
                    class: (!c.is_empty()).then(|| c.to_owned()),
                    ..Default::default()
                };
                (det, vec![])
            })
            .collect();
        d.append(&[], rows);
        let v = density_json(&d, 400.0, 200.0);
        assert_eq!(v["cell"], 2.0);
        assert_eq!(v["cols"], 200);
        assert_eq!(v["rows"], 100);
        assert_eq!(v["count"], 3);
        let counts: Vec<u64> = v["counts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_u64().unwrap())
            .collect();
        assert_eq!(counts.iter().sum::<u64>(), 3);
        assert_eq!(counts[5 * 200 + 5], 1);
        assert_eq!(counts[6 * 200 + 7], 1);
        assert_eq!(counts[95 * 200 + 195], 1);
        assert_eq!(v["classes"], json!([["", 1], ["T", 2]]));
    }
}
