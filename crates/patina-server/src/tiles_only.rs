//! `patina-server tiles-only`: the tile server behind a view-only site
//! (`docs/view-only.md`, step V5).
//!
//! It has no database and no accounts. The view-only Worker sends each
//! request with the image's slide URI in an `X-Patina-Uri` header (it reads
//! the URIs from the published manifest); this checks that the URI matches
//! the image id in the path and is a public-dataset or generated slide, then
//! answers `/api/v1/images/{id}/info`, `/tiles/...` and `/associated/...`
//! with the same code, and so the same bytes, as a full server. It is meant
//! to run where only the Worker can reach it, such as a Cloudflare
//! Container, one instance per image so each keeps its slide open.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use patina_core::{TileKey, TileSource};
use serde::Deserialize;

use crate::error::{ApiError, ApiResult};
use crate::pixels;

/// Open slides kept per instance.
const OPEN_SLIDES: u64 = 8;
/// Encoded tiles kept in memory.
const TILE_CACHE_BYTES: u64 = 256 << 20;

pub const HEADER: &str = "x-patina-uri";

type Encoded = Arc<(&'static str, Vec<u8>)>;

pub struct Tiles {
    sources: moka::sync::Cache<String, Arc<dyn TileSource>>,
    tiles: moka::sync::Cache<(String, u32, u64, u64), Encoded>,
}

impl Default for Tiles {
    fn default() -> Self {
        Self {
            sources: moka::sync::Cache::builder()
                .max_capacity(OPEN_SLIDES)
                .time_to_idle(std::time::Duration::from_secs(1800))
                .build(),
            tiles: moka::sync::Cache::builder()
                .weigher(|_, v: &Encoded| v.1.len().try_into().unwrap_or(u32::MAX))
                .max_capacity(TILE_CACHE_BYTES)
                .build(),
        }
    }
}

type St = State<Arc<Tiles>>;

/// The slide URI for image `id`, from the request: it must be the image's
/// own (the id is a hash of it) and one that may be shown to anyone.
fn uri_for(id: &str, headers: &HeaderMap) -> ApiResult<String> {
    let uri = headers
        .get(HEADER)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError::bad(format!("the {HEADER} header is needed")))?;
    if crate::db::image_id(uri) != id {
        return Err(ApiError::forbidden(format!("{uri} is not image {id}")));
    }
    if !crate::publish::publishable(uri, patina_core::setup::PUBLIC_SOURCE, &[]) {
        return Err(ApiError::forbidden(format!(
            "{uri} is not a public dataset's slide"
        )));
    }
    Ok(uri.to_owned())
}

async fn open(st: &Tiles, uri: String) -> ApiResult<Arc<dyn TileSource>> {
    let sources = st.sources.clone();
    tokio::task::spawn_blocking(move || -> ApiResult<Arc<dyn TileSource>> {
        if let Some(s) = sources.get(&uri) {
            return Ok(s);
        }
        let s = crate::server::open_uri(&uri)?;
        sources.insert(uri, s.clone());
        Ok(s)
    })
    .await
    .map_err(ApiError::internal)?
}

async fn info(
    State(st): St,
    UrlPath(i): UrlPath<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let source = open(&st, uri_for(&i, &headers)?).await?;
    Ok(axum::Json(source.info().clone()).into_response())
}

#[derive(Deserialize)]
struct TileQuery {
    #[serde(default)]
    c: Option<String>,
}

async fn tile(
    State(st): St,
    UrlPath((i, level, col, row)): UrlPath<(String, u32, u64, u64)>,
    Query(q): Query<TileQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let uri = uri_for(&i, &headers)?;
    let channels = crate::server::tile_channels_query(q.c.as_deref())?;
    // Keyed as the full server keys its tile cache.
    let key_uri = match &channels {
        Some(cs) => format!(
            "{uri}?c={}",
            cs.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
        ),
        None => uri.clone(),
    };
    let key = (key_uri, level, col, row);
    if let Some(t) = st.tiles.get(&key) {
        return Ok(pixels::image_response(t.0, t.1.clone()));
    }
    let source = open(&st, uri).await?;
    let tk = TileKey::new(level, col, row);
    let (mime, bytes) = tokio::task::spawn_blocking(move || {
        let t = match &channels {
            Some(cs) => pixels::pollster_block_on(source.tile_channels(tk, cs))?,
            None => pixels::pollster_block_on(source.tile(tk))?,
        };
        pixels::encode(t, true)
    })
    .await
    .map_err(ApiError::internal)??;
    st.tiles.insert(key, Arc::new((mime, bytes.clone())));
    Ok(pixels::image_response(mime, bytes))
}

async fn associated(
    State(st): St,
    UrlPath((i, name)): UrlPath<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let source = open(&st, uri_for(&i, &headers)?).await?;
    let (mime, bytes) = tokio::task::spawn_blocking(move || {
        let t = pixels::pollster_block_on(source.associated(&name))?;
        pixels::encode(t, false)
    })
    .await
    .map_err(ApiError::internal)??;
    Ok(pixels::image_response(mime, bytes))
}

/// The tile server's routes.
pub fn router(tiles: Arc<Tiles>) -> Router {
    Router::new()
        .route("/health", get(|| async { (StatusCode::OK, "ok") }))
        .route("/api/v1/images/{i}/info", get(info))
        .route("/api/v1/images/{i}/tiles/{level}/{col}/{row}", get(tile))
        .route("/api/v1/images/{i}/associated/{name}", get(associated))
        .with_state(tiles)
}

/// `patina-server tiles-only [--addr HOST:PORT]`.
pub fn main(addr: SocketAddr) -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|e| format!("{addr}: {e}"))?;
        println!("Tiles only, on http://{addr}");
        axum::serve(listener, router(Arc::new(Tiles::default())))
            .await
            .map_err(|e| e.to_string())
    })
}
