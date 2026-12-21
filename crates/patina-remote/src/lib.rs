//! Patina servers, from the client side.
//!
//! * [`HttpSource`]: a [`TileSource`] that reads one slide's tiles over
//!   HTTP or HTTPS, from the prototype routes or, with a sign-in token,
//!   from a project on the full server.
//! * [`ServerStore`]: a server's projects behind the `ProjectStore` trait.
//!
//! Tiles arrive as encoded JPEG or PNG bytes and are cached in that form by
//! [`CachedSource`]; the viewer decodes them on its worker threads. Both use
//! a blocking HTTP client inside the async methods, which is fine because the
//! desktop app polls tile futures on worker threads. The browser build will
//! use `fetch` instead.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use patina_core::{
    CachedSource, ChannelStats, PatinaError, Result, SlideInfo, Tile, TileData, TileFormat,
    TileKey, TileSource,
};
use serde::Deserialize;

pub mod http;
#[cfg(not(target_arch = "wasm32"))]
pub mod sso;
pub mod store;
pub mod studies;

pub use store::{ConnectOptions, Provider, ServerStore, server_info};

/// Encoded tiles kept in memory per remote slide.
pub const CACHE_BYTES: usize = 256 << 20;

/// One slide on a Patina server, addressed by its base URL, such as
/// `http://127.0.0.1:7171/slides/demo`.
pub struct HttpSource {
    base: String,
    agent: http::Agent,
    token: Option<String>,
    info: SlideInfo,
    /// The server's `/stats` answer, asked for once.
    stats: OnceLock<Option<Vec<ChannelStats>>>,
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
    /// Connect to a slide URL. A bare server URL (no `/slides/` or
    /// `/api/v1/images/` in it) opens the first slide the server lists.
    pub fn connect(url: &str) -> Result<Self> {
        Self::connect_with(url, http::Agent::new(&ConnectOptions::default())?, None)
    }

    /// Connect with a given HTTP agent and, for a project slide on the full
    /// server, a sign-in token.
    pub fn connect_with(url: &str, agent: http::Agent, token: Option<String>) -> Result<Self> {
        let url = url.trim_end_matches('/');
        let get =
            |u: &str| -> Result<Vec<u8>> { Ok(store::call_get(&agent, u, token.as_deref())?.1) };
        // A project slide (`/slides/`) or a server-wide image (`/images/`).
        let base = if url.contains("/slides/") || url.contains("/api/v1/images/") {
            url.to_owned()
        } else {
            let list: Vec<SlideEntry> = parse_json(&get(&format!("{url}/slides"))?)?;
            let first = list
                .first()
                .ok_or_else(|| PatinaError::NotFound(format!("{url} lists no slides")))?;
            format!("{url}/slides/{}", first.id)
        };
        let info: SlideInfo = parse_json(&get(&format!("{base}/info"))?)?;
        if info.levels.is_empty() {
            return Err(PatinaError::Unsupported(
                "remote slide has no levels".into(),
            ));
        }
        Ok(Self {
            base,
            agent,
            token,
            info,
            stats: OnceLock::new(),
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base
    }

    /// A tile's URL; for a multichannel slide, with only `channels`.
    fn tile_path(&self, key: TileKey, channels: &[u32]) -> String {
        let mut url = format!("{}/tiles/{}/{}/{}", self.base, key.level, key.col, key.row);
        if !self.info.channels.is_rgb() {
            let list: Vec<String> = channels.iter().map(u32::to_string).collect();
            url.push_str("?c=");
            url.push_str(&list.join(","));
        }
        url
    }

    /// Read an image. In the browser this is a `fetch` unless the caller
    /// is waiting on it synchronously ([`http::blocking`]).
    async fn get_image(&self, url: &str, width: u32, height: u32) -> Result<Tile> {
        let r = self
            .agent
            .call_async("GET", url, self.token.as_deref(), None, "")
            .await?;
        let (ctype, bytes) = (r.content_type, r.body);
        if ctype.as_deref() == Some(patina_core::wire::CHANNELS_MIME) {
            return patina_core::wire::decode_channels(&bytes);
        }
        let format = match ctype.as_deref() {
            Some("image/png") => TileFormat::Png,
            _ => TileFormat::Jpeg,
        };
        Ok(Tile {
            width,
            height,
            data: TileData::Encoded { format, bytes },
        })
    }
}

fn parse_json<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(http_err)
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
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
        self.get_image(&url, w, h).await
    }

    async fn associated(&self, name: &str) -> Result<Tile> {
        // Size is unknown until decoded; the viewer reads it from the image.
        self.get_image(&format!("{}/associated/{name}", self.base), 0, 0)
            .await
    }

    async fn tile_channels(&self, key: TileKey, channels: &[u32]) -> Result<Tile> {
        if self.info.channels.is_rgb() {
            return self.tile(key).await;
        }
        self.info.check_key(key)?;
        let (_, _, w, h) = self
            .info
            .tile_bounds(key)
            .ok_or(PatinaError::TileOutOfRange {
                level: key.level,
                col: key.col,
                row: key.row,
            })?;
        self.get_image(&self.tile_path(key, channels), w, h).await
    }

    async fn precomputed_stats(&self) -> Option<Vec<ChannelStats>> {
        // Only a server's image route has `/stats`; an older server, or a
        // slide it can't summarise, answers 404 and the viewer reads tiles.
        if self.info.channels.is_rgb() || !self.base.contains("/api/v1/images/") {
            return None;
        }
        if let Some(s) = self.stats.get() {
            return s.clone();
        }
        let url = format!("{}/stats", self.base);
        let got: Option<Vec<ChannelStats>> = match self
            .agent
            .call_async("GET", &url, self.token.as_deref(), None, "")
            .await
        {
            Ok(r) => serde_json::from_slice(&r.body).ok(),
            Err(_) => None,
        };
        self.stats.get_or_init(|| got).clone()
    }

    fn tile_url(&self, key: TileKey, channels: &[u32]) -> Option<String> {
        // A bearer token cannot ride along on a plain URL; the browser build
        // signs in with a cookie instead and has no token.
        if self.token.as_deref().is_some_and(|t| !t.is_empty()) {
            return None;
        }
        self.info.tile_bounds(key)?;
        Some(self.tile_path(key, channels))
    }
}

/// Connect to a slide URL and put an encoded-tile cache in front of it.
pub fn open(url: &str) -> Result<Arc<dyn TileSource>> {
    Ok(Arc::new(CachedSource::new(
        HttpSource::connect(url)?,
        CACHE_BYTES,
    )))
}
