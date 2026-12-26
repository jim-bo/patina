//! Any region of a project slide as one picture, for an agent with no
//! desktop window, and the record of which regions were looked at.
//!
//! - `POST /api/v1/projects/{p}/slides/{s}/region` renders a region, or an
//!   annotation with a margin, as one JPEG or PNG: H&E as scanned or as the
//!   slide's saved display shows it, multichannel slides with chosen
//!   channels, colours and contrast;
//! - `GET /api/v1/projects/{p}/slides/{s}/views` lists what was looked at,
//!   when, by whom and at what zoom, and how much of the slide and of its
//!   edge that covers.
//!
//! Regions shrink by averaging every source pixel, not by sampling some of
//! them, so thin handwriting stays visible in an overview. Each region is
//! audited and recorded before it is sent: if the record can't be kept, no
//! picture goes out.

use crate::error::ErrorBody;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use patina_analysis::image::{Bands, Image, read_region_from};
use patina_core::coverage::{covered, edge_band, finest_grid};
use patina_core::histogram::RangePreset;
use patina_core::{
    ChannelDisplay, ChannelStats, Channels, DisplayAdjust, Slide, SlideInfo, TileSource,
};
use patina_figure::{Display, Pixels};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::ViewRow;
use crate::error::{ApiError, ApiResult};
use crate::server::{AGENT_HEADER, Caller, Handle, Server, St, open_once, p_id};

/// Longest side of a picture when `max_size` is left out.
pub const DEFAULT_SIZE: u32 = 1024;
/// Longest side of a picture. A square this size is 69 x 69 of the 28 px
/// patches Claude's vision reads, under the 4784 it takes without
/// shrinking the picture again.
pub const MAX_SIZE: u32 = 1932;
/// Most source samples (pixels times channels) read for one picture.
const MAX_SAMPLES: f64 = 100e6;
/// Most samples held in memory at once: larger reads go in strips.
const STRIP_SAMPLES: usize = 16_000_000;
/// A PNG over this goes out as JPEG (`/mcp` sends at most 5 MB inline).
const MAX_PNG_BYTES: usize = 5_000_000;
/// Margin around an annotation: a tenth of its longer side, at least this
/// many level-0 pixels.
const MARGIN: f64 = 64.0;
/// Width of the slide's edge band, as a fraction of its shorter side.
const EDGE: f64 = 0.05;
/// Most views listed in one reply.
const LISTED: usize = 200;

/// How multichannel intensities become brightness.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Contrast {
    /// The slide's saved display settings, or `auto` when none are saved.
    #[default]
    Saved,
    /// Each channel over the slide's own range, as the viewer's Auto does.
    /// An RGB slide shows as scanned, without saved adjustments.
    Auto,
    /// Each channel stretched to the values inside this region, which
    /// brings out faint marks.
    Region,
}

/// A channel to show, by name or index, with its own range and colour.
#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[serde(untagged)]
pub(crate) enum ChannelAsk {
    Index(u32),
    Name(String),
    Full(ChannelFull),
}

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChannelFull {
    /// Name or index.
    #[schema(value_type = serde_json::Value)]
    channel: Value,
    /// Intensity shown black, and intensity shown at full colour.
    min: Option<f32>,
    max: Option<f32>,
    /// `#rrggbb`.
    color: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Encoding {
    Jpeg,
    Png,
}

#[derive(Debug, Clone, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RegionBody {
    /// x, y, width, height in level-0 pixels; the whole slide when both
    /// this and `annotation` are left out.
    region: Option<[f64; 4]>,
    /// An annotation's id: its bounds with a small margin.
    annotation: Option<String>,
    /// Longest side of the picture in pixels (default 1024, at most 1932).
    max_size: Option<u32>,
    /// Channels to show (multichannel slides); the slide's visible ones
    /// when left out.
    channels: Option<Vec<ChannelAsk>>,
    #[serde(default)]
    contrast: Contrast,
    format: Option<Encoding>,
}

/// The size of the picture of a region and the level-0 pixels each of its
/// pixels covers: never enlarged beyond the scan.
fn output_size(region: [f64; 4], max_size: u32) -> (u32, u32, f64) {
    let ds = (region[2].max(region[3]) / f64::from(max_size)).max(1.0);
    let n = |v: f64| ((v / ds).round() as u32).max(1);
    (n(region[2]), n(region[3]), ds)
}

/// The part of `r` on a slide of this size, or why there is none.
fn clip(r: [f64; 4], info: &SlideInfo) -> ApiResult<[f64; 4]> {
    let (w, h) = (info.width() as f64, info.height() as f64);
    if r.iter().any(|v| !v.is_finite()) || r[2] <= 0.0 || r[3] <= 0.0 {
        return Err(ApiError::bad(
            "region is [x, y, width, height] in level-0 pixels, with a width and height above 0",
        ));
    }
    // Whole pixels, so a view's recorded edges are the ones that were read.
    let (x0, y0) = (r[0].max(0.0).floor(), r[1].max(0.0).floor());
    let (x1, y1) = ((r[0] + r[2]).min(w).ceil(), (r[1] + r[3]).min(h).ceil());
    if x1 <= x0 || y1 <= y0 {
        return Err(ApiError::bad(format!(
            "the region is outside the slide, which is {w} x {h} pixels"
        )));
    }
    Ok([x0, y0, x1 - x0, y1 - y0])
}

/// The bounds of a GeoJSON geometry, as x, y, width, height.
fn geometry_bounds(g: &Value) -> Option<[f64; 4]> {
    fn walk(v: &Value, b: &mut [f64; 4]) {
        let Some(a) = v.as_array() else { return };
        if let (Some(x), Some(y)) = (
            a.first().and_then(Value::as_f64),
            a.get(1).and_then(Value::as_f64),
        ) {
            *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        } else {
            a.iter().for_each(|v| walk(v, b));
        }
    }
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    walk(&g["coordinates"], &mut b);
    if let Some(parts) = g["geometries"].as_array() {
        parts.iter().for_each(|p| walk(&p["coordinates"], &mut b));
    }
    (b[2] >= b[0]).then_some([b[0], b[1], b[2] - b[0], b[3] - b[1]])
}

/// Read a region at `ds` level-0 pixels per output pixel, averaging every
/// pixel of the pyramid level it comes from. Samples that are not numbers
/// (float images use them for "no data") count as nothing.
fn read_averaged(
    src: &dyn TileSource,
    region: [f64; 4],
    (w, h): (u32, u32),
    ds: f64,
    bands: Bands<'_>,
) -> ApiResult<Image> {
    let info = src.info();
    let from = info.best_level_for_downsample(ds);
    let level = &info.levels[from as usize];
    // Each output pixel is the mean of k x k reads, no further apart than
    // the level's own pixels.
    let k = ((ds / level.downsample) - 1e-3).ceil().max(1.0) as usize;
    let nch = match bands {
        Bands::All => info.channels.count(),
        Bands::Some(c) => c.len(),
    };
    let (w, h) = (w as usize, h as usize);
    if (w * k) as f64 * (h * k) as f64 * nch as f64 > MAX_SAMPLES {
        return Err(ApiError::bad(format!(
            "this slide has no smaller pyramid level to read this from ({} is the nearest, and the picture needs {ds:.1}x): ask for a smaller region or a smaller max_size{}",
            format_args!("{:.1}x", level.downsample),
            if nch > 1 && !info.channels.is_rgb() {
                ", or fewer channels"
            } else {
                ""
            }
        )));
    }
    let fill = if info.channels.is_rgb() { 255.0 } else { 0.0 };
    let mut out = Image::new(w, h, nch, fill);
    let rows = (STRIP_SAMPLES / (w * k * k * nch)).max(1);
    let mut y = 0;
    while y < h {
        let n = rows.min(h - y);
        // By name: the reads are a little closer together than the level's
        // pixels, so left to choose it would read the next finer level.
        let part = read_region_from(
            src,
            from,
            region[0],
            region[1] + y as f64 * ds,
            w * k,
            n * k,
            ds / k as f64,
            bands,
            fill,
        )?;
        for oy in 0..n {
            for ox in 0..w {
                for c in 0..nch {
                    let (mut sum, mut count) = (0f32, 0f32);
                    for sy in oy * k..(oy + 1) * k {
                        for sx in ox * k..(ox + 1) * k {
                            let v = part.data[(sy * w * k + sx) * nch + c];
                            if v.is_finite() {
                                sum += v;
                                count += 1.0;
                            }
                        }
                    }
                    out.data[((y + oy) * w + ox) * nch + c] =
                        if count > 0.0 { sum / count } else { fill };
                }
            }
        }
        y += n;
    }
    Ok(out)
}

/// The range that shows all of `samples` but the 0.1% at each end.
fn stretch(samples: impl Iterator<Item = f32>) -> (f32, f32) {
    let mut v: Vec<f32> = samples.collect();
    if v.is_empty() {
        return (0.0, 1.0);
    }
    v.sort_unstable_by(f32::total_cmp);
    let last = v.len() - 1;
    let cut = (v.len() as f64 * patina_core::histogram::AUTO_SATURATION) as usize;
    let (lo, hi) = (v[cut.min(last)], v[last - cut.min(last)]);
    if hi > lo {
        (lo, hi)
    } else if v[last] > v[0] {
        (v[0], v[last])
    } else {
        (lo, lo + 1.0)
    }
}

/// A channel's place in the slide, by name (case ignored; another spelling
/// of its marker will do) or index.
fn find_channel(names: &[String], want: &Value) -> ApiResult<usize> {
    match want {
        Value::Number(n) => n.as_u64().map(|n| n as usize),
        Value::String(s) => names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(s))
            .or_else(|| {
                names
                    .iter()
                    .position(|n| patina_core::views::is_marker(n, s))
            }),
        _ => None,
    }
    .filter(|&i| i < names.len())
    .ok_or_else(|| {
        ApiError::bad(format!(
            "no channel {want}; the slide has {}",
            names.join(", ")
        ))
    })
}

/// `#rrggbb` as a colour.
fn color(s: &str) -> ApiResult<[u8; 3]> {
    let h = s.trim_start_matches('#');
    (h.len() == 6)
        .then(|| u32::from_str_radix(h, 16).ok())
        .flatten()
        .map(|v| [(v >> 16) as u8, (v >> 8) as u8, v as u8])
        .ok_or_else(|| ApiError::bad(format!("color is #rrggbb, not {s:?}")))
}

/// A multichannel slide's channel names: the project's own where set.
fn channel_names(slide: &Slide, info: &SlideInfo) -> Vec<String> {
    match slide.apply_to(info).channels {
        Channels::Multi { channels, .. } => channels
            .iter()
            .enumerate()
            .map(|(i, c)| c.label(i))
            .collect(),
        Channels::Rgb => Vec::new(),
    }
}

/// One channel of the picture: its index in the slide, how it is shown,
/// and whether the caller set its range.
type Shown = (usize, ChannelDisplay, bool);

/// Which channels to show and how: the ones asked for, or the visible ones
/// of the slide's saved settings.
fn shown_channels(
    b: &RegionBody,
    names: &[String],
    all: &[ChannelDisplay],
) -> ApiResult<Vec<Shown>> {
    let mut out: Vec<Shown> = Vec::new();
    let Some(asked) = &b.channels else {
        out.extend(
            all.iter()
                .enumerate()
                .filter(|(_, d)| d.visible)
                .map(|(i, d)| (i, *d, false)),
        );
        if out.is_empty() {
            return Err(ApiError::bad(format!(
                "no channel is set to show; name some in channels: {}",
                names.join(", ")
            )));
        }
        return Ok(out);
    };
    for a in asked {
        let (i, full) = match a {
            ChannelAsk::Index(i) => (find_channel(names, &json!(i))?, None),
            ChannelAsk::Name(n) => (find_channel(names, &json!(n))?, None),
            ChannelAsk::Full(f) => (find_channel(names, &f.channel)?, Some(f)),
        };
        if out.iter().any(|(j, ..)| *j == i) {
            return Err(ApiError::bad(format!(
                "channel {} is listed twice",
                names[i]
            )));
        }
        let mut d = all[i];
        d.visible = true;
        let mut set = false;
        if let Some(f) = full {
            match (f.min, f.max) {
                (Some(lo), Some(hi)) if hi > lo => {
                    (d.min, d.max) = (lo, hi);
                    set = true;
                }
                (None, None) => {}
                _ => {
                    return Err(ApiError::bad(format!(
                        "give both min and max for {}, with max above min",
                        names[i]
                    )));
                }
            }
            if let Some(c) = &f.color {
                d.color = color(c)?;
            }
        }
        out.push((i, d, set));
    }
    if out.is_empty() {
        return Err(ApiError::bad("channels names at least one channel"));
    }
    Ok(out)
}

/// Channel statistics by slide URI.
pub(crate) type StatsCache = moka::sync::Cache<String, Arc<Vec<ChannelStats>>>;

/// The slide's channel statistics, read once and kept.
pub(crate) fn stats(
    kept: &StatsCache,
    uri: &str,
    src: &dyn TileSource,
) -> ApiResult<Arc<Vec<ChannelStats>>> {
    if let Some(s) = kept.get(uri) {
        return Ok(s);
    }
    let s = Arc::new(crate::pixels::pollster_block_on(
        patina_core::channel_stats(src),
    )?);
    kept.insert(uri.to_owned(), s.clone());
    Ok(s)
}

/// Pixels as a JPEG, or as a PNG when asked for and not too big to send.
fn encode(rgba: &[u8], w: u32, h: u32, want: Encoding) -> ApiResult<(Encoding, Vec<u8>)> {
    let rgb: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let img = image::RgbImage::from_raw(w, h, rgb)
        .ok_or_else(|| ApiError::internal("bad picture buffer"))?;
    let mut out = std::io::Cursor::new(Vec::new());
    if want == Encoding::Png {
        img.write_to(&mut out, image::ImageFormat::Png)
            .map_err(ApiError::internal)?;
        if out.get_ref().len() <= MAX_PNG_BYTES {
            return Ok((Encoding::Png, out.into_inner()));
        }
        out = std::io::Cursor::new(Vec::new());
    }
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, crate::pixels::JPEG_QUALITY)
        .encode_image(&img)
        .map_err(ApiError::internal)?;
    Ok((Encoding::Jpeg, out.into_inner()))
}

/// What the slide shows by default: its saved settings, if any.
enum Saved {
    Rgb(DisplayAdjust),
    Channels(Option<Vec<ChannelDisplay>>),
}

/// Render the region. Blocks: call it off the async workers. Returns the
/// reply (with the file) and the channels as recorded with the view.
fn render(
    kept: &StatsCache,
    uri: &str,
    src: &dyn TileSource,
    names: &[String],
    saved: Saved,
    region: [f64; 4],
    b: &RegionBody,
) -> ApiResult<(Value, f64, Value)> {
    let info = src.info();
    let max = b.max_size.unwrap_or(DEFAULT_SIZE).clamp(1, MAX_SIZE);
    let (w, h, ds) = output_size(region, max);
    let mut out = json!({});
    let (px, display, channels) = match (saved, &info.channels) {
        (Saved::Channels(saved), Channels::Multi { pixel_type, .. }) => {
            let from_file = |all: &mut Vec<ChannelDisplay>| -> ApiResult<()> {
                let stats = stats(kept, uri, src)?;
                for (d, s) in all
                    .iter_mut()
                    .zip(stats.iter())
                    .filter(|(_, s)| s.max > s.min)
                {
                    d.apply_preset(RangePreset::Auto, *pixel_type, Some(s));
                }
                Ok(())
            };
            let mut all = match saved {
                Some(d) if d.len() == names.len() => {
                    let mut d = d;
                    if b.contrast == Contrast::Auto {
                        from_file(&mut d)?;
                    }
                    d
                }
                _ => {
                    let mut d = ChannelDisplay::defaults(&info.channels);
                    if b.contrast != Contrast::Region {
                        from_file(&mut d)?;
                    }
                    d
                }
            };
            if b.contrast != Contrast::Saved {
                all.iter_mut().for_each(|d| d.gamma = 1.0);
            }
            let mut shown = shown_channels(b, names, &all)?;
            let bands: Vec<u32> = shown.iter().map(|(i, ..)| *i as u32).collect();
            let px = read_averaged(src, region, (w, h), ds, Bands::Some(&bands))?;
            if b.contrast == Contrast::Region {
                for (c, (_, d, _)) in shown.iter_mut().enumerate().filter(|(_, s)| !s.2) {
                    (d.min, d.max) = stretch(px.data.iter().skip(c).step_by(px.channels).copied());
                }
            }
            let list = shown
                .iter()
                .map(|(i, d, _)| {
                    json!({
                        "index": i,
                        "name": names[*i],
                        "min": d.min,
                        "max": d.max,
                        "color": format!("#{:02x}{:02x}{:02x}", d.color[0], d.color[1], d.color[2]),
                    })
                })
                .collect::<Value>();
            // Writing can be in one channel only: say what is left out.
            out["channels_not_shown"] = (0..names.len())
                .filter(|i| !shown.iter().any(|(j, ..)| j == i))
                .map(|i| json!(names[i]))
                .collect();
            let display = Display::Channels {
                names: shown.iter().map(|(i, ..)| names[*i].clone()).collect(),
                channels: shown.iter().map(|(_, d, _)| *d).collect(),
            };
            (px, display, list)
        }
        (saved, _) => {
            if b.channels.is_some() || b.contrast == Contrast::Region {
                return Err(ApiError::bad(
                    "this is an RGB slide: channels and contrast region are for multichannel slides (contrast auto shows it as scanned)",
                ));
            }
            let adjust = match saved {
                Saved::Rgb(a) if b.contrast == Contrast::Saved => a,
                _ => DisplayAdjust::IDENTITY,
            };
            if adjust != DisplayAdjust::IDENTITY {
                out["adjusted"] = json!(adjust);
            }
            let px = read_averaged(src, region, (w, h), ds, Bands::All)?;
            (px, Display::Rgb { adjust }, Value::Null)
        }
    };
    let rgba = patina_figure::render::shade(
        &Pixels {
            width: w,
            height: h,
            channels: px.channels,
            data: px.data,
        },
        &display,
    );
    let want = b.format.unwrap_or(Encoding::Jpeg);
    let (got, bytes) = encode(&rgba, w, h, want)?;
    if got != want {
        out["note"] = json!("the PNG was over 5 MB, so this is a JPEG");
    }
    let level = info.best_level_for_downsample(ds);
    out["region"] = json!(region);
    out["width"] = json!(w);
    out["height"] = json!(h);
    out["level"] = json!(level);
    out["level_downsample"] = json!(info.levels[level as usize].downsample);
    out["downsample"] = json!(ds);
    if !channels.is_null() {
        out["channels"] = channels.clone();
    }
    out["mime"] = json!(match got {
        Encoding::Jpeg => "image/jpeg",
        Encoding::Png => "image/png",
    });
    out["file_base64"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes));
    Ok((out, ds, channels))
}

/// Longest side of a thumbnail the server makes, as the app's.
const THUMB_PX: u32 = 256;
/// How long a request waits for its turn to make a thumbnail.
const THUMB_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// A slide's thumbnail: the stored one, or else one made now and stored, so
/// a project nobody opened in the app has covers too. `None` when the slide
/// can't be read at that size, or too many are being made. Only a few are
/// made at once, and a slide that failed is not tried again for a while.
pub(crate) async fn thumbnail(
    st: &Arc<Server>,
    user: &crate::db::User,
    h: &Handle,
    slide: &str,
) -> ApiResult<Option<Vec<u8>>> {
    let pid = p_id(h);
    let of = h.store.get_slide(&pid, &slide.to_owned()).await?;
    // Seen by those with access of their own, so made for them and not stored
    // with the project.
    let personal = patina_slide::is_account_url(&of.uri);
    if personal {
        st.check_personal(user, &of.uri).await?;
        if let Some(png) = st.personal_thumb(&of.uri) {
            return Ok(Some(png.to_vec()));
        }
    } else if let Some(png) = h.store.thumbnail(&pid, &slide.to_owned()).await? {
        return Ok(Some(png));
    }
    let slide = of;
    if st.thumbs.failed.contains_key(&slide.uri) {
        return Ok(None);
    }
    let Ok(Ok(_turn)) = tokio::time::timeout(THUMB_WAIT, st.thumbs.turns.acquire()).await else {
        return Ok(None);
    };
    // Someone else may have made it while this one waited.
    if personal {
        if let Some(png) = st.personal_thumb(&slide.uri) {
            return Ok(Some(png.to_vec()));
        }
    } else if let Some(png) = h.store.thumbnail(&pid, &slide.id).await? {
        return Ok(Some(png));
    }
    let made = async {
        // Not kept open: an open slide holds what was read of it, up to
        // hundreds of megabytes, and covers of slides nobody views would
        // fill the memory (issue 496).
        let (uri, src) = if personal {
            st.open_for(user, slide.uri.clone()).await?
        } else {
            open_once(st, slide.uri.clone()).await?
        };
        let info = src.info().clone();
        let saved = h.store.load_display(&pid, &slide.id).await?;
        let saved = if info.channels.is_rgb() {
            Saved::Rgb(saved.map_or(DisplayAdjust::IDENTITY, |d| d.adjust))
        } else {
            Saved::Channels(saved.map(|d| d.channels))
        };
        let names = channel_names(&slide, &info);
        let body = RegionBody {
            region: None,
            annotation: None,
            max_size: Some(THUMB_PX),
            channels: None,
            contrast: Contrast::Saved,
            format: Some(Encoding::Png),
        };
        let whole = [0.0, 0.0, info.width() as f64, info.height() as f64];
        let st = st.clone();
        let (out, ..) = tokio::task::spawn_blocking(move || {
            render(
                &st.channel_stats,
                &uri,
                src.as_ref(),
                &names,
                saved,
                whole,
                &body,
            )
        })
        .await
        .map_err(ApiError::internal)??;
        base64::engine::general_purpose::STANDARD
            .decode(out["file_base64"].as_str().unwrap_or_default())
            .map_err(ApiError::internal)
    }
    .await;
    match made {
        Ok(png) if personal => {
            st.keep_personal_thumb(&slide.uri, &png);
            Ok(Some(png))
        }
        Ok(png) => {
            // One it can't keep is still good to show.
            if let Err(e) = h.store.set_thumbnail(&pid, &slide.id, &png).await {
                log::warn!("keeping the thumbnail of slide {}: {e}", slide.id);
            }
            Ok(Some(png))
        }
        Err(e) => {
            log::info!("no thumbnail for slide {}: {e:?}", slide.id);
            // One person's trouble is not another's.
            if !personal {
                st.thumbs.failed.insert(slide.uri, ());
            }
            Ok(None)
        }
    }
}

/// A thumbnail as a JPEG, for a slide in no project: default colours.
pub(crate) fn thumbnail_jpeg(uri: &str, src: &dyn TileSource) -> ApiResult<Vec<u8>> {
    let info = src.info();
    let (names, saved) = match &info.channels {
        Channels::Rgb => (Vec::new(), Saved::Rgb(DisplayAdjust::IDENTITY)),
        Channels::Multi { channels, .. } => (
            channels.iter().map(|c| c.name.clone()).collect(),
            Saved::Channels(None),
        ),
    };
    let body = RegionBody {
        region: None,
        annotation: None,
        max_size: Some(THUMB_PX),
        channels: None,
        contrast: Contrast::Saved,
        format: Some(Encoding::Jpeg),
    };
    let whole = [0.0, 0.0, info.width() as f64, info.height() as f64];
    let kept = StatsCache::new(1);
    let (out, ..) = render(&kept, uri, src, &names, saved, whole, &body)?;
    base64::engine::general_purpose::STANDARD
        .decode(out["file_base64"].as_str().unwrap_or_default())
        .map_err(ApiError::internal)
}

/// Thumbnails being made: turns, and the slides (by URI) that failed.
pub(crate) struct Thumbs {
    turns: tokio::sync::Semaphore,
    failed: moka::sync::Cache<String, ()>,
}

impl Default for Thumbs {
    fn default() -> Self {
        Self {
            turns: tokio::sync::Semaphore::new(2),
            failed: moka::sync::Cache::builder()
                .max_capacity(10_000)
                .time_to_live(std::time::Duration::from_secs(600))
                .build(),
        }
    }
}

/// Microns per level-0 pixel: the project's own setting, else the file's.
fn scan_um(slide: &Slide, info: &SlideInfo) -> Option<f64> {
    slide.pixel_size.map(|p| p[0]).or(info.microns_per_pixel)
}

/// One region of a slide as a picture an agent can look at, with the level
/// it was read from and its scale. The view is audited and recorded (see
/// `views`) before the picture is sent.
#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/slides/{s}/region",
    tag = "pixels",
    summary = "Any region of a slide as one JPEG or PNG, with chosen channels and contrast",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id")),
    request_body = RegionBody,
    responses((status = 200, description = "The picture (`file_base64`, `mime`), the region it shows, its size, the pyramid level read, level-0 pixels and microns per pixel, and the channels shown", body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn slide_region(
    State(st): St,
    c: Caller,
    headers: HeaderMap,
    UrlPath((p, s)): UrlPath<(String, String)>,
    Json(b): Json<RegionBody>,
) -> ApiResult<Json<Value>> {
    if b.region.is_some() && b.annotation.is_some() {
        return Err(ApiError::bad("give region or annotation, not both"));
    }
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let pid = p_id(&h);
    let slide = h.store.get_slide(&pid, &s).await?;
    let (uri, src) = st.open_for(&c.user, slide.uri.clone()).await?;
    let info = src.info().clone();
    let asked = match (&b.region, &b.annotation) {
        (Some(r), _) => *r,
        (None, Some(id)) => {
            let set = h.store.load_annotations(&pid, &s).await?;
            let [x, y, w, h] = set.features["features"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|f| f["id"] == id.as_str())
                .and_then(|f| geometry_bounds(&f["geometry"]))
                .ok_or_else(|| ApiError::not_found(format!("annotation {id}")))?;
            let m = (w.max(h) * 0.1).max(MARGIN);
            [x - m, y - m, w + 2.0 * m, h + 2.0 * m]
        }
        (None, None) => [0.0, 0.0, info.width() as f64, info.height() as f64],
    };
    let region = clip(asked, &info)?;
    let display = h.store.load_display(&pid, &slide.id).await?;
    let saved = if info.channels.is_rgb() {
        Saved::Rgb(display.map_or(DisplayAdjust::IDENTITY, |d| d.adjust))
    } else {
        Saved::Channels(display.map(|d| d.channels))
    };
    let names = channel_names(&slide, &info);
    let um = scan_um(&slide, &info);
    let st2 = st.clone();
    let (mut out, ds, channels) = tokio::task::spawn_blocking(move || {
        render(
            &st2.channel_stats,
            &uri,
            src.as_ref(),
            &names,
            saved,
            region,
            &b,
        )
    })
    .await
    .map_err(ApiError::internal)??;
    out["slide"] = json!({ "id": slide.id, "name": slide.name, "width": info.width(), "height": info.height() });
    out["um_per_px"] = json!(um.map(|u| u * ds));
    out["scan_um_per_px"] = json!(um);
    let view = ViewRow {
        at: String::new(),
        by: c.user.login.clone(),
        agent: headers.contains_key(AGENT_HEADER),
        region,
        downsample: ds,
        channels,
        via: "region".into(),
    };
    st.db.add_view(&p, &slide.id, &view).await?;
    st.db
        .audit(
            &c.user.login,
            "slide_region",
            Some(&p),
            Some(&slide.id),
            json!({ "region": region, "downsample": ds, "agent": view.agent }),
        )
        .await?;
    Ok(Json(out))
}

/// Record that an agent read one tile, as [`slide_region`] does a region.
pub(crate) async fn record_tile(
    st: &Server,
    c: &Caller,
    (p, s): (&str, &str),
    info: &SlideInfo,
    (level, col, row): (u32, u64, u64),
) -> ApiResult<()> {
    let Some(l) = info.levels.get(level as usize) else {
        return Ok(());
    };
    let t = f64::from(info.tile_size) * l.downsample;
    let region = clip([col as f64 * t, row as f64 * t, t, t], info)?;
    st.db
        .add_view(
            p,
            s,
            &ViewRow {
                at: String::new(),
                by: c.user.login.clone(),
                agent: true,
                region,
                downsample: l.downsample,
                channels: Value::Null,
                via: "tile".into(),
            },
        )
        .await?;
    Ok(())
}

#[derive(Deserialize)]
pub(crate) struct ViewsQuery {
    um_per_px: Option<f64>,
    downsample: Option<f64>,
    channel: Option<String>,
    since: Option<String>,
    grid: Option<usize>,
}

/// Most cells along the long edge of a `grid`.
const GRID_MAX: usize = 512;

/// Which regions of a slide were looked at, by whom, when and at what
/// zoom, and the share of the slide and of its edge they cover at each
/// zoom. Views in the desktop app or the browser are not recorded.
#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/slides/{s}/views",
    tag = "pixels",
    summary = "The regions of a slide that were looked at, and how much of it they cover",
    params(("p" = String, Path, description = "Project id"), ("s" = String, Path, description = "Slide id"), ("um_per_px" = Option<f64>, Query, description = "Coverage at this many microns per pixel or finer"), ("downsample" = Option<f64>, Query, description = "The same as level-0 pixels per pixel"), ("channel" = Option<String>, Query, description = "Count only views that showed this channel (name or index)"), ("since" = Option<String>, Query, description = "Count only views at or after this time (RFC 3339, UTC)"), ("grid" = Option<usize>, Query, description = "Also return the slide as cells, this many along its long edge (1 to 512), each with the finest downsample it was seen at, or null")),
    responses((status = 200, body = serde_json::Value), (status = 400, description = "Bad request", body = ErrorBody), (status = 401, description = "Not signed in", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn slide_views(
    State(st): St,
    c: Caller,
    UrlPath((p, s)): UrlPath<(String, String)>,
    Query(q): Query<ViewsQuery>,
) -> ApiResult<Json<Value>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let slide = h.store.get_slide(&p_id(&h), &s).await?;
    let (_, src) = st.open_for(&c.user, slide.uri.clone()).await?;
    let info = src.info().clone();
    let um = scan_um(&slide, &info);
    let zooms: Vec<f64> = match (q.um_per_px, q.downsample, um) {
        (Some(_), Some(_), _) => {
            return Err(ApiError::bad("give um_per_px or downsample, not both"));
        }
        (Some(z), ..) if !(z.is_finite() && z > 0.0) => {
            return Err(ApiError::bad("um_per_px is a number above 0"));
        }
        (_, Some(z), _) if !(z.is_finite() && z > 0.0) => {
            return Err(ApiError::bad("downsample is a number above 0"));
        }
        (Some(_), _, None) => {
            return Err(ApiError::bad(
                "this slide's pixel size is not known: give downsample instead of um_per_px",
            ));
        }
        (Some(z), _, Some(um)) => vec![z / um],
        (_, Some(d), _) => vec![d],
        (.., Some(um)) => [16.0, 8.0, 4.0, 2.0, 1.0].map(|z| z / um).into(),
        _ => vec![64.0, 32.0, 16.0, 8.0, 4.0],
    };
    let channel = match &q.channel {
        None => None,
        Some(_) if info.channels.is_rgb() => {
            return Err(ApiError::bad("this is an RGB slide: it has no channels"));
        }
        Some(n) => {
            let names = channel_names(&slide, &info);
            let by_name = find_channel(&names, &json!(n));
            Some(match n.parse::<u64>() {
                Ok(i) if by_name.is_err() => find_channel(&names, &json!(i))?,
                _ => by_name?,
            })
        }
    };
    let since = match &q.since {
        None => None,
        Some(s) => Some(patina_core::time::parse_time(s).ok_or_else(|| {
            ApiError::bad(format!(
                "since is a time such as 2026-12-22T15:04:05Z or 2026-12-22T10:04:05-05:00, not {s:?}"
            ))
        })?),
    };
    if q.grid.is_some_and(|n| !(1..=GRID_MAX).contains(&n)) {
        return Err(ApiError::bad(format!("grid is 1 to {GRID_MAX}")));
    }
    let long = q.grid;
    let mut rows = st.db.views(&p, &slide.id).await?;
    if let Some(since) = since.map(patina_core::time::rfc3339) {
        rows.retain(|r| r.at.as_str() >= since.as_str());
    }
    // Channels in none of these views: nobody has looked at them.
    let never: Option<Vec<String>> = (!info.channels.is_rgb()).then(|| {
        channel_names(&slide, &info)
            .into_iter()
            .enumerate()
            .filter(|(i, _)| {
                !rows
                    .iter()
                    .filter_map(|r| r.channels.as_array())
                    .flatten()
                    .any(|c| c["index"] == *i)
            })
            .map(|(_, n)| n)
            .collect()
    });
    if let Some(i) = channel {
        rows.retain(|r| {
            r.channels
                .as_array()
                .is_some_and(|a| a.iter().any(|c| c["index"] == i))
        });
    }
    let total = rows.len();
    let (w, h) = (info.width() as f64, info.height() as f64);
    let band = w.min(h) * EDGE;
    let views: Vec<_> = rows.iter().map(ViewRow::view).collect();
    let (coverage, grid) = tokio::task::spawn_blocking(move || {
        let grid = long.map(|n| {
            let (cols, rows, cells) = finest_grid(&views, w, h, n);
            json!({ "cols": cols, "rows": rows, "downsample": cells })
        });
        let (whole, edge) = ([[0.0, 0.0, w, h]], edge_band(w, h, band));
        let coverage = zooms
            .iter()
            .map(|&ds| {
                json!({
                    "downsample": ds,
                    "um_per_px": um.map(|u| u * ds),
                    "slide": covered(&views, &whole, ds),
                    "edge": covered(&views, &edge, ds),
                })
            })
            .collect::<Value>();
        (coverage, grid)
    })
    .await
    .map_err(ApiError::internal)?;
    let listed: Vec<Value> = rows
        .iter()
        .rev()
        .take(LISTED)
        .map(|r| {
            let mut v = json!(r);
            v["um_per_px"] = json!(um.map(|u| u * r.downsample));
            v
        })
        .collect();
    let mut out = json!({
        "slide": { "id": slide.id, "name": slide.name, "width": w, "height": h },
        "scan_um_per_px": um,
        "edge_band_px": band,
        "coverage": coverage,
        "total": total,
        "views": listed,
    });
    if let Some(n) = never {
        out["channels_never_shown"] = json!(n);
    }
    if let Some(g) = grid {
        out["grid"] = g;
    }
    Ok(Json(out))
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    let slide = "/api/v1/projects/{p}/slides/{s}";
    Router::new()
        .route(&format!("{slide}/region"), post(slide_region))
        .route(&format!("{slide}/views"), get(slide_views))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_never_enlarged() {
        assert_eq!(output_size([0.0, 0.0, 100.0, 50.0], 1024), (100, 50, 1.0));
        assert_eq!(
            output_size([0.0, 0.0, 4096.0, 2048.0], 1024),
            (1024, 512, 4.0)
        );
        assert_eq!(output_size([0.0, 0.0, 9000.0, 1.0], 1000).1, 1);
    }

    #[test]
    fn bounds_come_from_any_geometry() {
        let g = json!({"type": "MultiPolygon", "coordinates": [[[[1, 2], [5, 2], [5, 9], [1, 2]]], [[[0, 3], [2, 3], [2, 4], [0, 3]]]]});
        assert_eq!(geometry_bounds(&g), Some([0.0, 2.0, 5.0, 7.0]));
        assert_eq!(
            geometry_bounds(&json!({"type": "Point", "coordinates": [3, 4]})),
            Some([3.0, 4.0, 0.0, 0.0])
        );
        assert_eq!(geometry_bounds(&Value::Null), None);
    }

    /// A made-up slide that notes the levels it was read at.
    struct Watched(
        patina_core::SyntheticSource,
        std::sync::Mutex<std::collections::BTreeSet<u32>>,
    );

    #[async_trait::async_trait]
    impl TileSource for Watched {
        fn info(&self) -> &patina_core::SlideInfo {
            self.0.info()
        }
        async fn tile(&self, key: patina_core::TileKey) -> patina_core::Result<patina_core::Tile> {
            self.1.lock().unwrap().insert(key.level);
            self.0.tile(key).await
        }
        async fn associated(&self, name: &str) -> patina_core::Result<patina_core::Tile> {
            self.0.associated(name).await
        }
    }

    #[test]
    fn a_thumbnail_reads_one_level() {
        // 156 level-0 pixels to a thumbnail's; the levels are 1, 4, 16, 64
        // and 256.
        let s = Watched(
            patina_core::SyntheticSource::new(40_000, 30_000, 256),
            Default::default(),
        );
        thumbnail_jpeg("made-up", &s).unwrap();
        assert_eq!(
            s.1.into_inner().unwrap().into_iter().collect::<Vec<_>>(),
            [3]
        );
    }

    #[test]
    fn a_stretch_spans_the_values() {
        assert_eq!(stretch([3.0, 1.0, 2.0].into_iter()), (1.0, 3.0));
        assert_eq!(stretch([7.0; 4].into_iter()), (7.0, 8.0));
        // A few written pixels in 10,000 still count.
        let v = (0..10_000).map(|i| if i < 5 { 90.0 } else { 10.0 });
        assert_eq!(stretch(v), (10.0, 90.0));
    }
}
