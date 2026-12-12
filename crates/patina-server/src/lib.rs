//! Prototype tile server for Patina.
//!
//! The server is never required: the desktop app works fully on its own.
//! This Phase 1 prototype proves that remote tiles render as smoothly as
//! local ones. It serves the slides named on its command line, with no
//! accounts or projects. The real server (Phase 5) adds accounts, groups with
//! permission levels, projects and server-side annotations behind the same
//! routes.
//!
//! Tiles are served as JPEG (quality 90), so the client's cache holds the
//! small encoded form.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use patina_core::{PatinaError, Tile, TileData, TileKey, TileSource};
use serde::Serialize;

/// The HTTP routes. `patina-remote` is the client.
pub mod routes {
    /// `GET`: the slides on this server, as `[{id, name}]`.
    pub const SLIDES: &str = "/slides";
    /// `GET`: `SlideInfo` as JSON.
    pub const SLIDE_INFO: &str = "/slides/{id}/info";
    /// `GET`: one tile of the regular grid, as JPEG.
    pub const TILE: &str = "/slides/{id}/tiles/{level}/{col}/{row}";
    /// `GET`: an associated image (`label`, `macro`, `thumbnail`), as PNG.
    pub const ASSOCIATED: &str = "/slides/{id}/associated/{name}";
    /// `GET` / `PUT`: GeoJSON annotations with a revision number (Phase 5).
    pub const ANNOTATIONS: &str = "/slides/{id}/annotations";
}

/// JPEG quality for served tiles.
pub const JPEG_QUALITY: u8 = 90;

/// Slides served, by id.
#[derive(Default, Clone)]
pub struct Slides {
    by_id: BTreeMap<String, Arc<dyn TileSource>>,
}

impl Slides {
    /// Add a slide. The id is made URL-safe and unique.
    pub fn add(&mut self, id: &str, source: Arc<dyn TileSource>) -> String {
        let base: String = id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let mut id = base.clone();
        let mut n = 2;
        while self.by_id.contains_key(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        self.by_id.insert(id.clone(), source);
        id
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.by_id.keys().map(String::as_str)
    }
}

#[derive(Serialize)]
struct Entry {
    id: String,
    name: String,
}

struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, self.1).into_response()
    }
}

impl From<PatinaError> for ApiError {
    fn from(e: PatinaError) -> Self {
        let code = match e {
            PatinaError::NotFound(_) | PatinaError::TileOutOfRange { .. } => StatusCode::NOT_FOUND,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        ApiError(code, e.to_string())
    }
}

type AppState = Arc<Slides>;

fn slide(state: &AppState, id: &str) -> Result<Arc<dyn TileSource>, ApiError> {
    state
        .by_id
        .get(id)
        .cloned()
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no slide {id}")))
}

async fn list(State(state): State<AppState>) -> Json<Vec<Entry>> {
    Json(
        state
            .by_id
            .iter()
            .map(|(id, s)| Entry {
                id: id.clone(),
                name: s.info().name.clone(),
            })
            .collect(),
    )
}

async fn info(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<patina_core::SlideInfo>, ApiError> {
    Ok(Json(slide(&state, &id)?.info().clone()))
}

/// Encode a tile. Already-encoded tiles pass through unchanged.
fn encode(tile: Tile, jpeg: bool) -> Result<(&'static str, Vec<u8>), ApiError> {
    let rgba = match tile.data {
        TileData::Encoded { format, bytes } => {
            let mime = match format {
                patina_core::TileFormat::Jpeg => "image/jpeg",
                patina_core::TileFormat::Png => "image/png",
            };
            return Ok((mime, bytes));
        }
        TileData::Rgba8(px) => px,
        TileData::Channels { .. } => {
            return Err(ApiError(
                StatusCode::NOT_IMPLEMENTED,
                "multichannel tiles are served from the multiplex phase on".into(),
            ));
        }
    };
    let internal =
        |e: image::ImageError| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    let img = image::RgbaImage::from_raw(tile.width, tile.height, rgba)
        .ok_or_else(|| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "bad tile buffer".into()))?;
    let mut out = Cursor::new(Vec::new());
    if jpeg {
        let rgb = image::DynamicImage::ImageRgba8(img).into_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
            .encode_image(&rgb)
            .map_err(internal)?;
        Ok(("image/jpeg", out.into_inner()))
    } else {
        img.write_to(&mut out, image::ImageFormat::Png)
            .map_err(internal)?;
        Ok(("image/png", out.into_inner()))
    }
}

fn image_response(mime: &'static str, bytes: Vec<u8>) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime),
            // Tiles of a slide never change.
            (header::CACHE_CONTROL, "public, max-age=86400, immutable"),
        ],
        bytes,
    )
        .into_response()
}

async fn tile(
    State(state): State<AppState>,
    Path((id, level, col, row)): Path<(String, u32, u64, u64)>,
) -> Result<Response, ApiError> {
    let source = slide(&state, &id)?;
    let key = TileKey::new(level, col, row);
    // Slide reads and JPEG encoding block, so keep them off the async workers.
    let (mime, bytes) = tokio::task::spawn_blocking(move || {
        let t = pollster_block_on(source.tile(key))?;
        encode(t, true)
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(image_response(mime, bytes))
}

async fn associated(
    State(state): State<AppState>,
    Path((id, name)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let source = slide(&state, &id)?;
    let (mime, bytes) = tokio::task::spawn_blocking(move || {
        let t = pollster_block_on(source.associated(&name))?;
        encode(t, false)
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(image_response(mime, bytes))
}

/// Local sources finish their futures in one poll, so a tiny executor is
/// enough inside `spawn_blocking`.
fn pollster_block_on<F: std::future::Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

/// The router, for embedding or tests.
pub fn router(slides: Slides) -> Router {
    Router::new()
        .route(routes::SLIDES, get(list))
        .route(routes::SLIDE_INFO, get(info))
        .route(routes::TILE, get(tile))
        .route(routes::ASSOCIATED, get(associated))
        .with_state(Arc::new(slides))
}

/// Serve until Ctrl-C.
pub async fn serve(slides: Slides, addr: std::net::SocketAddr) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    log::info!("serving on http://{}", listener.local_addr()?);
    axum::serve(listener, router(slides))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
}
