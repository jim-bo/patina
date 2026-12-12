//! A [`TileSource`] that reads from a Patina server over HTTP.
//!
//! Tiles arrive as encoded JPEG or PNG bytes and are cached in that form by
//! [`CachedSource`]; the viewer decodes them on its worker threads. This is
//! the Phase 1 prototype that proves remote tiles render smoothly. It uses a
//! blocking HTTP client inside the async methods, which is fine because the
//! desktop app polls tile futures on worker threads. The browser build will
//! use `fetch` instead.

use std::io::Read;
use std::sync::Arc;

use async_trait::async_trait;
use patina_core::{
    CachedSource, PatinaError, Result, SlideInfo, Tile, TileData, TileFormat, TileKey, TileSource,
};
use serde::Deserialize;

/// Encoded tiles kept in memory per remote slide.
pub const CACHE_BYTES: usize = 256 << 20;

/// One slide on a Patina server, addressed by its base URL, such as
/// `http://127.0.0.1:7171/slides/demo`.
pub struct HttpSource {
    base: String,
    agent: ureq::Agent,
    info: SlideInfo,
}

/// An entry of `GET /slides`.
#[derive(Debug, Clone, Deserialize)]
pub struct SlideEntry {
    pub id: String,
    pub name: String,
}

fn http_err(e: impl std::fmt::Display) -> PatinaError {
    PatinaError::Backend(format!("http: {e}"))
}

/// True if `s` looks like a URL this crate can open.
pub fn is_url(s: &str) -> bool {
    s.starts_with("http://") || s.starts_with("https://")
}

impl HttpSource {
    /// Connect to a slide URL. A bare server URL (no `/slides/` in it) opens
    /// the first slide the server lists.
    pub fn connect(url: &str) -> Result<Self> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(30)))
            .build()
            .into();
        let url = url.trim_end_matches('/');
        let base = if url.contains("/slides/") {
            url.to_owned()
        } else {
            let list: Vec<SlideEntry> = get_json(&agent, &format!("{url}/slides"))?;
            let first = list
                .first()
                .ok_or_else(|| PatinaError::NotFound(format!("{url} lists no slides")))?;
            format!("{url}/slides/{}", first.id)
        };
        let info: SlideInfo = get_json(&agent, &format!("{base}/info"))?;
        if info.levels.is_empty() {
            return Err(PatinaError::Unsupported(
                "remote slide has no levels".into(),
            ));
        }
        Ok(Self { base, agent, info })
    }

    pub fn base_url(&self) -> &str {
        &self.base
    }

    fn get_image(&self, url: &str, width: u32, height: u32) -> Result<Tile> {
        let mut resp = self.agent.get(url).call().map_err(|e| match e {
            ureq::Error::StatusCode(404) => PatinaError::NotFound(url.to_owned()),
            e => http_err(e),
        })?;
        let format = match resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
        {
            Some("image/png") => TileFormat::Png,
            _ => TileFormat::Jpeg,
        };
        let mut bytes = Vec::new();
        resp.body_mut()
            .as_reader()
            .read_to_end(&mut bytes)
            .map_err(http_err)?;
        Ok(Tile {
            width,
            height,
            data: TileData::Encoded { format, bytes },
        })
    }
}

fn get_json<T: serde::de::DeserializeOwned>(agent: &ureq::Agent, url: &str) -> Result<T> {
    let body = agent
        .get(url)
        .call()
        .map_err(http_err)?
        .body_mut()
        .read_to_string()
        .map_err(http_err)?;
    serde_json::from_str(&body).map_err(http_err)
}

#[async_trait]
impl TileSource for HttpSource {
    fn info(&self) -> &SlideInfo {
        &self.info
    }

    async fn tile(&self, key: TileKey) -> Result<Tile> {
        self.info.check_key(key)?;
        let (_, _, w, h) = self
            .info
            .tile_bounds(key)
            .ok_or(PatinaError::TileOutOfRange {
                level: key.level,
                col: key.col,
                row: key.row,
            })?;
        let url = format!("{}/tiles/{}/{}/{}", self.base, key.level, key.col, key.row);
        self.get_image(&url, w, h)
    }

    async fn associated(&self, name: &str) -> Result<Tile> {
        // Size is unknown until decoded; the viewer reads it from the image.
        self.get_image(&format!("{}/associated/{name}", self.base), 0, 0)
    }
}

/// Connect to a slide URL and put an encoded-tile cache in front of it.
pub fn open(url: &str) -> Result<Arc<dyn TileSource>> {
    Ok(Arc::new(CachedSource::new(
        HttpSource::connect(url)?,
        CACHE_BYTES,
    )))
}
