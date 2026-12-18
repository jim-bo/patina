//! Pixels: tiles and associated images, encoded for the wire.
//!
//! Tiles are served as JPEG (quality 90), so the client's cache holds the
//! small encoded form. This module also keeps the Phase 1 prototype routes
//! (`/slides/...`), which serve the slide files named on the command line
//! to anyone, with no accounts; `patina-server --demo` and the end-to-end
//! tests use them.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use patina_core::{Tile, TileData, TileKey, TileSource};
use serde::Serialize;

/// The prototype routes. `patina-remote`'s `HttpSource` is the client; the
/// same suffixes (`/info`, `/tiles/...`, `/associated/...`) follow a project
/// slide's URL on the full server.
pub mod routes {
    /// `GET`: the slides on this server, as `[{id, name}]`.
    pub const SLIDES: &str = "/slides";
    /// `GET`: `SlideInfo` as JSON.
    pub const SLIDE_INFO: &str = "/slides/{id}/info";
    /// `GET`: one tile of the regular grid, as JPEG.
    pub const TILE: &str = "/slides/{id}/tiles/{level}/{col}/{row}";
    /// `GET`: an associated image (`label`, `macro`, `thumbnail`), as PNG.
    pub const ASSOCIATED: &str = "/slides/{id}/associated/{name}";
}

/// JPEG quality for served tiles.
pub const JPEG_QUALITY: u8 = 90;

/// Slides served, by id.
#[derive(Default, Clone)]
pub struct Slides {
    pub(crate) by_id: BTreeMap<String, Arc<dyn TileSource>>,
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

use crate::error::ApiError;

pub(crate) type AppState = Arc<Slides>;

fn slide(state: &AppState, id: &str) -> Result<Arc<dyn TileSource>, ApiError> {
    state
        .by_id
        .get(id)
        .cloned()
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, format!("no slide {id}")))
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
pub(crate) fn encode(tile: Tile, jpeg: bool) -> Result<(&'static str, Vec<u8>), ApiError> {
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
            let bytes = patina_core::wire::encode_channels(&tile).expect("channel tile");
            return Ok((patina_core::wire::CHANNELS_MIME, bytes));
        }
    };
    let internal =
        |e: image::ImageError| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    let img = image::RgbaImage::from_raw(tile.width, tile.height, rgba)
        .ok_or_else(|| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "bad tile buffer"))?;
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

/// JPEG quality for view tiles' channels (see [`patina_core::wire::ViewTile`]).
pub const VIEW_JPEG_QUALITY: u8 = 90;

/// Read one tile for the wire: RGB tiles as JPEG, multichannel tiles as raw
/// planes, or, with `view`, as view tiles (8-bit JPEG per channel, a tenth
/// of the size or less). Blocks: call it off the async workers.
pub(crate) fn read_tile(
    source: &Arc<dyn TileSource>,
    uri: &str,
    key: TileKey,
    channels: Option<&[u32]>,
    view: bool,
) -> Result<(&'static str, Vec<u8>), ApiError> {
    let t = match channels {
        Some(cs) => pollster_block_on(source.tile_channels(key, cs))?,
        None => pollster_block_on(source.tile(key))?,
    };
    if view && matches!(t.data, TileData::Channels { .. }) {
        let scales = view_scales(source, uri)?;
        let v = patina_core::wire::ViewTile::from_tile(
            &t,
            |c| {
                scales.get(c as usize).copied().unwrap_or_else(|| {
                    patina_core::wire::view_scale(patina_core::PixelType::U16, 32_767.5)
                })
            },
            grey_jpeg,
        )?;
        return Ok((patina_core::wire::VIEW_MIME, v.encode()));
    }
    encode(t, true)
}

/// Each channel's view-tile scale for an image, worked out once from its
/// coarsest level and kept by URI.
pub(crate) fn view_scales(
    source: &Arc<dyn TileSource>,
    uri: &str,
) -> Result<Arc<Vec<patina_core::wire::ViewScale>>, ApiError> {
    use std::sync::OnceLock;
    type Scales = Arc<Vec<patina_core::wire::ViewScale>>;
    static CACHE: OnceLock<moka::sync::Cache<String, Scales>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| moka::sync::Cache::builder().max_capacity(256).build());
    if let Some(s) = cache.get(uri) {
        return Ok(s);
    }
    let info = source.info();
    let patina_core::Channels::Multi {
        pixel_type,
        channels,
    } = &info.channels
    else {
        return Ok(Arc::new(Vec::new()));
    };
    let all: Vec<u32> = (0..channels.len() as u32).collect();
    let level = info.levels.len().saturating_sub(1) as u32;
    let l = info
        .levels
        .last()
        .ok_or_else(|| ApiError::internal("image has no levels"))?;
    let ts = u64::from(info.tile_size.max(1));
    let mut max = vec![0f32; all.len()];
    for row in 0..l.height.div_ceil(ts) {
        for col in 0..l.width.div_ceil(ts) {
            let t = pollster_block_on(source.tile_channels(TileKey::new(level, col, row), &all))?;
            if let TileData::Channels {
                pixel_type: pt,
                channels: got,
                planes,
            } = &t.data
            {
                for (&c, plane) in got.iter().zip(planes) {
                    let m = (0..plane.len() / pt.bytes())
                        .map(|i| pt.sample(plane, i))
                        .fold(0f32, f32::max);
                    if let Some(slot) = max.get_mut(c as usize) {
                        *slot = slot.max(m);
                    }
                }
            }
        }
    }
    let scales: Scales = Arc::new(
        max.iter()
            .map(|&m| patina_core::wire::view_scale(*pixel_type, m))
            .collect(),
    );
    cache.insert(uri.to_owned(), scales.clone());
    Ok(scales)
}

/// 8-bit greyscale codes as a JPEG.
fn grey_jpeg(codes: &[u8], width: u32, height: u32) -> patina_core::Result<Vec<u8>> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, VIEW_JPEG_QUALITY)
        .encode(codes, width, height, image::ExtendedColorType::L8)
        .map_err(|e| patina_core::PatinaError::Backend(e.to_string()))?;
    Ok(out)
}

pub(crate) fn image_response(mime: &'static str, bytes: Vec<u8>) -> Response {
    // Tiles of a slide never change.
    cached_image(mime, bytes, "public, max-age=86400, immutable")
}

/// A tile of a project slide: the browser may keep it, shared caches may
/// not, since it needed a sign-in.
pub(crate) fn private_image_response(mime: &'static str, bytes: Vec<u8>) -> Response {
    cached_image(mime, bytes, "private, max-age=86400, immutable")
}

fn cached_image(mime: &'static str, bytes: Vec<u8>, cache: &'static str) -> Response {
    (
        [(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, cache)],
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
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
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
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(image_response(mime, bytes))
}

/// Local sources finish their futures in one poll, so a tiny executor is
/// enough inside `spawn_blocking`.
pub(crate) fn pollster_block_on<F: std::future::Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

/// The prototype router alone: the slides in `slides`, open to anyone.
pub fn router(slides: Slides) -> Router {
    legacy_routes().with_state(Arc::new(slides))
}

pub(crate) fn legacy_routes() -> Router<AppState> {
    Router::new()
        .route(routes::SLIDES, get(list))
        .route(routes::SLIDE_INFO, get(info))
        .route(routes::TILE, get(tile))
        .route(routes::ASSOCIATED, get(associated))
}
