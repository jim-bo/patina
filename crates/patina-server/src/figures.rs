//! Multipanel figures kept in server projects ([`patina_figure`]), so an
//! agent working over `/mcp` (Claude Desktop, say) can build a figure from
//! a project's slides the way a person does in the desktop app's Figure
//! mode.
//!
//! - `GET  /api/v1/projects/{p}/figures` the project's figures;
//! - `POST .../figures` start one (name and page settings);
//! - `GET  .../figures/{f}` one figure: its panels, where each sits on the
//!   page, the issues found without reading pixels, and a draft legend;
//! - `PATCH .../figures/{f}` page settings (name, preset or width_mm,
//!   columns, gutter_mm, dpi, font_pt, letter_pt, letters);
//! - `DELETE .../figures/{f}`;
//! - `POST .../figures/{f}/panels` add a region of a project slide, or an
//!   inset (`inset_of`) magnifying part of a panel;
//! - `PATCH .../figures/{f}/panels/{panel}` caption, scale bar, colour,
//!   region, channels, position (`to`, `by`) and marks;
//! - `DELETE .../figures/{f}/panels/{panel}`;
//! - `GET  .../figures/{f}/preview` a small PNG to look at;
//! - `GET  .../figures/{f}/export` the figure as PNG, TIFF or SVG at print
//!   resolution, or (`format=json`) what an export records beside the
//!   file: issues, legend and methods text.
//!
//! Panels name project slides by id; a panel never carries a file path, so
//! a figure can show only slides of its own project, and only to people
//! who may see that project. Seeing figures needs the right to see the
//! project; making and changing one needs the right to annotate it, and
//! changing or deleting someone else's figure needs the right to edit
//! other people's annotations. Every change needs the revision the caller
//! read (`base_revision`, optional): a newer one is a conflict.

use crate::error::ErrorBody;
use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use patina_core::phi_standing::PhiStanding;
use patina_core::{Action, ChannelDisplay, Channels, DisplayAdjust, TileSource};
use patina_figure::check::Issue;
use patina_figure::export::Format;
use patina_figure::render::Options;
use patina_figure::{Display, Figure, PixelReader, Pixels, SlideRef, edit};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::FigureRow;
use crate::error::{ApiError, ApiResult};
use crate::server::{Caller, Handle, Server, St, open_cached, p_id};

/// Most pixels an export may have (about 60 megapixels: a 183 mm wide,
/// 240 mm tall page at 600 dpi fits).
pub const MAX_EXPORT_PIXELS: f64 = 60e6;

/// Most panels in one figure.
pub const MAX_PANELS: usize = 48;

/// How a server figure names a project slide: never by its file.
fn slide_uri(id: &str) -> String {
    format!("slide:{id}")
}

fn conflict(msg: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, msg)
}

fn parse(row: &FigureRow) -> ApiResult<Figure> {
    serde_json::from_str(&row.definition).map_err(ApiError::internal)
}

async fn row_of(st: &Server, p: &str, f: &str) -> ApiResult<FigureRow> {
    st.db
        .figure(p, f)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("figure {f}")))
}

/// The figure's slides that may show patient information.
async fn phi_issues(st: &Server, p: &str, h: &Handle, fig: &Figure) -> Vec<Issue> {
    let ids = fig.panels.iter().filter_map(|p| p.slide.id.as_deref());
    let mut slides = HashMap::new();
    for id in ids {
        if !slides.contains_key(id)
            && let Ok(s) = h.store.get_slide(&p_id(h), &id.to_owned()).await
        {
            slides.insert(id.to_owned(), s);
        }
    }
    let states = st.db.phi_states(p).await.unwrap_or_else(|e| {
        log::warn!("PHI states for a figure: {e}");
        HashMap::new()
    });
    patina_figure::check::check_phi(fig, |r| {
        let s = slides.get(r.id.as_deref()?)?;
        Some(PhiStanding::of(s, states.get(&s.id).map(|x| x.0.as_str())))
    })
}

/// A figure as the API returns it: its row, the figure itself, and the
/// summary (panels with letters and placement, issues, draft legend).
fn detail(row: &FigureRow, fig: &Figure, phi: Vec<Issue>) -> Value {
    let mut v = edit::summary(fig, phi);
    v["id"] = json!(row.id);
    v["owner"] = json!(row.owner);
    v["revision"] = json!(row.revision);
    v["updated_at"] = json!(row.updated_at);
    v["figure"] = json!(fig);
    v
}

// ---------------------------------------------------------------- reading

/// Reads panels through the project's slides, opened before rendering.
struct Reader {
    sources: HashMap<String, Arc<dyn TileSource>>,
}

impl PixelReader for Reader {
    fn read(
        &self,
        slide: &SlideRef,
        region: [f64; 4],
        width: u32,
        height: u32,
    ) -> Result<Pixels, String> {
        let id = slide.id.as_deref().ok_or("not a project slide")?;
        let src = self
            .sources
            .get(id)
            .ok_or_else(|| format!("slide {id} is not in this project"))?;
        let rgb = src.info().channels.is_rgb();
        let down = region[2] / f64::from(width.max(1));
        let img = patina_analysis::image::read_region(
            src.as_ref(),
            region[0],
            region[1],
            width as usize,
            height as usize,
            down,
            patina_analysis::image::Bands::All,
            if rgb { 255.0 } else { 0.0 },
        )
        .map_err(|e| e.to_string())?;
        Ok(Pixels {
            width,
            height,
            channels: img.channels,
            data: img.data,
        })
    }
}

/// Open every slide the figure's panels name, if it is still in the
/// project. Panels of slides that are gone render as "not available".
async fn reader(st: &Server, h: &Handle, fig: &Figure) -> Reader {
    let mut sources = HashMap::new();
    let pid = p_id(h);
    for p in &fig.panels {
        let Some(id) = p.slide.id.clone() else {
            continue;
        };
        if sources.contains_key(&id) {
            continue;
        }
        let Ok(slide) = h.store.get_slide(&pid, &id).await else {
            continue;
        };
        if let Ok((_, src)) = open_cached(st, slide.uri).await {
            sources.insert(id, src);
        }
    }
    Reader { sources }
}

/// A project slide as a panel source: its reference and display settings
/// (the slide's saved ones, or the defaults), with only `channels` shown
/// when given (names or indices).
async fn panel_source(
    st: &Server,
    h: &Handle,
    slide_id: &str,
    channels: &Value,
) -> ApiResult<(SlideRef, Display)> {
    let pid = p_id(h);
    let slide = h.store.get_slide(&pid, &slide_id.to_owned()).await?;
    let (_, src) = open_cached(st, slide.uri.clone()).await?;
    let info = src.info().clone();
    let saved = h.store.load_display(&pid, &slide.id).await?;
    let display = if info.channels.is_rgb() {
        Display::Rgb {
            adjust: saved.map_or(DisplayAdjust::IDENTITY, |d| d.adjust),
        }
    } else {
        let names: Vec<String> = match slide.apply_to(&info).channels {
            Channels::Multi { channels, .. } => channels.into_iter().map(|c| c.name).collect(),
            Channels::Rgb => Vec::new(),
        };
        let mut shown = match saved {
            Some(d) if d.channels.len() == names.len() => d.channels,
            _ => {
                // Nothing saved: range each channel as the viewer does on
                // opening (Auto), not over the whole pixel type, which
                // leaves 16-bit channels nearly black (N51).
                let mut d = ChannelDisplay::defaults(&info.channels);
                if let Channels::Multi { pixel_type, .. } = &info.channels
                    && let Ok(stats) = patina_core::histogram::channel_stats(src.as_ref()).await
                {
                    // A flat channel keeps the full range: Auto would
                    // squeeze it to one value and show it black.
                    for (c, s) in d.iter_mut().zip(&stats).filter(|(_, s)| s.max > s.min) {
                        c.apply_preset(
                            patina_core::histogram::RangePreset::Auto,
                            *pixel_type,
                            Some(s),
                        );
                    }
                }
                d
            }
        };
        show_only(&names, &mut shown, channels)?;
        Display::Channels {
            names,
            channels: shown,
        }
    };
    let r = SlideRef {
        uri: slide_uri(&slide.id),
        name: slide.name.clone(),
        id: Some(slide.id.clone()),
        width: info.width(),
        height: info.height(),
        microns_per_pixel: slide.pixel_size.map(|p| p[0]).or(info.microns_per_pixel),
    };
    Ok((r, display))
}

/// Show only the channels `which` names (by name, case ignored, or index).
fn show_only(names: &[String], shown: &mut [ChannelDisplay], which: &Value) -> ApiResult<()> {
    let Some(list) = which.as_array() else {
        return Ok(());
    };
    let mut on = vec![false; shown.len()];
    for w in list {
        let i = match w {
            Value::Number(n) => n.as_u64().map(|n| n as usize),
            Value::String(s) => names.iter().position(|n| n.eq_ignore_ascii_case(s)),
            _ => None,
        }
        .filter(|&i| i < shown.len())
        .ok_or_else(|| {
            ApiError::bad(format!(
                "no channel {w}; the slide has {}",
                names.join(", ")
            ))
        })?;
        on[i] = true;
    }
    for (c, on) in shown.iter_mut().zip(on) {
        c.visible = on;
    }
    Ok(())
}

// ---------------------------------------------------------------- changing

/// Change a figure under the project's write lock: the caller must be
/// able to annotate, and own the figure or edit others' annotations.
async fn change(
    st: &Server,
    c: &Caller,
    p: &str,
    f: &str,
    base_revision: Option<u64>,
    apply: impl FnOnce(&mut Figure) -> Result<(), String>,
) -> ApiResult<Json<Value>> {
    let (h, _guard, access) = st.writable(&c.user, p, Action::Annotate).await?;
    let row = row_of(st, p, f).await?;
    if row.owner != c.user.login {
        access
            .check(Action::EditOthersAnnotations)
            .map_err(ApiError::forbidden)?;
    }
    if let Some(b) = base_revision
        && b != row.revision
    {
        let mut e = conflict(format!(
            "figure {f} changed since revision {b} (now {}); read it again",
            row.revision
        ));
        e.conflict = Some((b, row.revision));
        return Err(e);
    }
    let mut fig = parse(&row)?;
    apply(&mut fig).map_err(ApiError::bad)?;
    if fig.panels.len() > MAX_PANELS {
        return Err(ApiError::bad(format!(
            "a figure has at most {MAX_PANELS} panels"
        )));
    }
    let text = serde_json::to_string(&fig).map_err(ApiError::internal)?;
    let rev = st
        .db
        .update_figure(f, row.revision, &fig.name, &text)
        .await?
        .ok_or_else(|| conflict(format!("figure {f} changed meanwhile; read it again")))?;
    let row = FigureRow {
        revision: rev,
        name: fig.name.clone(),
        updated_at: crate::db::now(),
        ..row
    };
    Ok(Json(detail(&row, &fig, phi_issues(st, p, &h, &fig).await)))
}

fn base_revision(b: &Value) -> Option<u64> {
    b["base_revision"].as_u64()
}

// ---------------------------------------------------------------- routes

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/figures",
    tag = "figures",
    summary = "A project's figures",
    params(("p" = String, Path, description = "Project id")),
    responses((status = 200, description = "id, name, owner, revision, updated_at and panel count of each", body = Object), (status = 401, description = "Not signed in", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn list(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    st.visible(&c.user, &p).await?;
    let figures: Vec<Value> = st
        .db
        .figures(&p)
        .await?
        .iter()
        .map(|r| {
            let panels = parse(r).map(|f| f.panels.len()).unwrap_or(0);
            json!({
                "id": r.id, "name": r.name, "owner": r.owner, "revision": r.revision,
                "updated_at": r.updated_at, "panels": panels,
            })
        })
        .collect();
    Ok(Json(json!({ "figures": figures })))
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/figures",
    tag = "figures",
    summary = "Start a figure",
    params(("p" = String, Path, description = "Project id")),
    request_body(content = Object, description = "name, and optionally preset or width_mm, columns, gutter_mm, dpi, font_pt, letter_pt, letters"),
    responses((status = 200, description = "The figure", body = Object), (status = 400, description = "Bad request", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody))
)]
pub(crate) async fn create(
    State(st): St,
    c: Caller,
    UrlPath(p): UrlPath<String>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let (_h, _guard, _) = st.writable(&c.user, &p, Action::Annotate).await?;
    let name = b["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Figure 1");
    let mut fig = Figure::new(name);
    edit::set(&mut fig, &b).map_err(ApiError::bad)?;
    let id = format!(
        "fig-{}",
        &crate::auth::new_token()?.replace(['-', '_'], "x")[..12]
    );
    let text = serde_json::to_string(&fig).map_err(ApiError::internal)?;
    st.db
        .insert_figure(&id, &p, &fig.name, &c.user.login, &text)
        .await?;
    st.audit(
        &c.user,
        "figure_create",
        Some(&p),
        Some(&id),
        json!({ "name": fig.name }),
    )
    .await;
    let row = row_of(&st, &p, &id).await?;
    Ok(Json(detail(&row, &fig, Vec::new())))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/figures/{f}",
    tag = "figures",
    summary = "One figure: panels, placement, issues and draft legend",
    params(("p" = String, Path, description = "Project id"), ("f" = String, Path, description = "Figure id")),
    responses((status = 200, description = "The figure", body = Object), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn get_one(
    State(st): St,
    c: Caller,
    UrlPath((p, f)): UrlPath<(String, String)>,
) -> ApiResult<Json<Value>> {
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let row = row_of(&st, &p, &f).await?;
    let fig = parse(&row)?;
    let mut v = detail(&row, &fig, phi_issues(&st, &p, &h, &fig).await);
    v["methods"] = json!(patina_figure::legend::methods(&fig, None));
    Ok(Json(v))
}

#[utoipa::path(
    patch,
    path = "/api/v1/projects/{p}/figures/{f}",
    tag = "figures",
    summary = "Change a figure's page settings",
    params(("p" = String, Path, description = "Project id"), ("f" = String, Path, description = "Figure id")),
    request_body(content = Object, description = "name, preset or width_mm, columns, gutter_mm, dpi, font_pt, letter_pt, letters; base_revision"),
    responses((status = 200, description = "The figure", body = Object), (status = 400, description = "Bad request", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 409, description = "Changed since base_revision", body = ErrorBody))
)]
pub(crate) async fn set(
    State(st): St,
    c: Caller,
    UrlPath((p, f)): UrlPath<(String, String)>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    change(&st, &c, &p, &f, base_revision(&b), |fig| edit::set(fig, &b)).await
}

#[utoipa::path(
    delete,
    path = "/api/v1/projects/{p}/figures/{f}",
    tag = "figures",
    summary = "Delete a figure",
    params(("p" = String, Path, description = "Project id"), ("f" = String, Path, description = "Figure id")),
    responses((status = 204, description = "Done"), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn delete(
    State(st): St,
    c: Caller,
    UrlPath((p, f)): UrlPath<(String, String)>,
) -> ApiResult<StatusCode> {
    let (_h, _guard, access) = st.writable(&c.user, &p, Action::Annotate).await?;
    let row = row_of(&st, &p, &f).await?;
    if row.owner != c.user.login {
        access
            .check(Action::EditOthersAnnotations)
            .map_err(ApiError::forbidden)?;
    }
    st.db.delete_figure(&f).await?;
    st.audit(
        &c.user,
        "figure_delete",
        Some(&p),
        Some(&f),
        json!({ "name": row.name, "figure": row.definition }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/api/v1/projects/{p}/figures/{f}/panels",
    tag = "figures",
    summary = "Add a panel: a region of a project slide, or an inset of a panel",
    params(("p" = String, Path, description = "Project id"), ("f" = String, Path, description = "Figure id")),
    request_body(content = Object, description = "slide and region ([x, y, width, height], level-0 pixels; the whole slide when left out), caption, group, channels (names or indices to show); or inset_of (a panel letter or id), region, caption, color; base_revision"),
    responses((status = 200, description = "The figure", body = Object), (status = 400, description = "Bad request", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody), (status = 409, description = "Changed since base_revision", body = ErrorBody))
)]
pub(crate) async fn add_panel(
    State(st): St,
    c: Caller,
    UrlPath((p, f)): UrlPath<(String, String)>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    let region = edit::rect_arg(&b["region"], "region").map_err(ApiError::bad)?;
    if let Some(parent) = b["inset_of"].as_str() {
        let region = region.ok_or_else(|| ApiError::bad("an inset needs region"))?;
        let parent = parent.to_owned();
        return change(&st, &c, &p, &f, base_revision(&b), |fig| {
            let i = fig
                .find(&parent)
                .ok_or_else(|| format!("no panel {parent}"))?;
            edit::add_inset(fig, i, region, &b).map(|_| ())
        })
        .await;
    }
    let slide = b["slide"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::bad("slide is required (or inset_of for an inset)"))?;
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let (sref, display) = panel_source(&st, &h, slide, &b["channels"]).await?;
    let region = region.unwrap_or([0.0, 0.0, sref.width as f64, sref.height as f64]);
    change(&st, &c, &p, &f, base_revision(&b), |fig| {
        let panel = edit::new_panel(fig, sref, region, display, &b);
        fig.panels.push(panel);
        Ok(())
    })
    .await
}

#[utoipa::path(
    patch,
    path = "/api/v1/projects/{p}/figures/{f}/panels/{panel}",
    tag = "figures",
    summary = "Change a panel",
    params(("p" = String, Path, description = "Project id"), ("f" = String, Path, description = "Figure id"), ("panel" = String, Path, description = "Panel letter or id")),
    request_body(content = Object, description = "caption, show_caption, channel_key, group, scale_bar, scale_bar_um, scale_bar_position, color, region, channels; to or by (move); mark ({arrow}, {box} or {text, at}); clear_marks; base_revision"),
    responses((status = 200, description = "The figure", body = Object), (status = 400, description = "Bad request", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody), (status = 409, description = "Changed since base_revision", body = ErrorBody))
)]
pub(crate) async fn edit_panel(
    State(st): St,
    c: Caller,
    UrlPath((p, f, panel)): UrlPath<(String, String, String)>,
    Json(b): Json<Value>,
) -> ApiResult<Json<Value>> {
    change(&st, &c, &p, &f, base_revision(&b), |fig| {
        let i = fig
            .find(&panel)
            .ok_or_else(|| format!("no panel {panel}"))?;
        edit::edit_panel(fig, i, &b)?;
        if b["channels"].is_array()
            && let Display::Channels { names, channels } = &mut fig.panels[i].display
        {
            show_only(names, channels, &b["channels"]).map_err(|e| e.message)?;
        }
        if b["clear_marks"].as_bool() == Some(true) {
            edit::mark(fig, i, &json!({"clear": true}))?;
        }
        if b["mark"].is_object() {
            edit::mark(fig, i, &b["mark"])?;
        }
        if b.get("to").is_some() || b.get("by").is_some() {
            edit::move_panel(fig, i, &b)?;
        }
        Ok(())
    })
    .await
}

#[utoipa::path(
    delete,
    path = "/api/v1/projects/{p}/figures/{f}/panels/{panel}",
    tag = "figures",
    summary = "Remove a panel (its insets become plain panels)",
    params(("p" = String, Path, description = "Project id"), ("f" = String, Path, description = "Figure id"), ("panel" = String, Path, description = "Panel letter or id")),
    responses((status = 200, description = "The figure", body = Object), (status = 400, description = "Bad request", body = ErrorBody), (status = 403, description = "Not allowed", body = ErrorBody))
)]
pub(crate) async fn remove_panel(
    State(st): St,
    c: Caller,
    UrlPath((p, f, panel)): UrlPath<(String, String, String)>,
) -> ApiResult<Json<Value>> {
    change(&st, &c, &p, &f, None, |fig| {
        let i = fig
            .find(&panel)
            .ok_or_else(|| format!("no panel {panel}"))?;
        edit::remove(fig, i).map(|_| ())
    })
    .await
}

#[derive(Deserialize, utoipa::IntoParams)]
pub(crate) struct RenderQuery {
    /// png (default), tiff, svg, or json for the export's record alone.
    #[serde(default)]
    format: Option<String>,
    /// Pixels per inch; the figure's own when left out.
    #[serde(default)]
    dpi: Option<f64>,
    /// Preview as seen with protanopia, deuteranopia, tritanopia or in
    /// greyscale (PNG and TIFF only).
    #[serde(default)]
    simulate: Option<String>,
    /// Return JSON: the export's record with the file as base64.
    #[serde(default)]
    embed: Option<bool>,
    /// With format=json: also encode as this format and give its size in
    /// `bytes`, without sending the file (the MCP's download link).
    #[serde(default)]
    size_of: Option<String>,
}

/// Render a figure the caller may see.
async fn rendered(
    st: &Server,
    c: &Caller,
    p: &str,
    f: &str,
    dpi: Option<f64>,
    simulate: Option<&str>,
) -> ApiResult<(
    Figure,
    patina_figure::Rendered,
    Option<patina_figure::Deficiency>,
)> {
    let (_, _, h) = st.visible(&c.user, p).await?;
    let row = row_of(st, p, f).await?;
    let fig = parse(&row)?;
    if fig.panels.is_empty() {
        return Err(ApiError::bad("the figure has no panels"));
    }
    let simulate = edit::simulate_arg(&json!(simulate)).map_err(ApiError::bad)?;
    let dpi = dpi.unwrap_or(fig.dpi);
    if !(20.0..=1200.0).contains(&dpi) {
        return Err(ApiError::bad("dpi is between 20 and 1200"));
    }
    let lay = patina_figure::layout(&fig);
    let px = |mm: f64| mm / patina_figure::layout::MM_PER_INCH * dpi;
    if px(lay.width_mm) * px(lay.height_mm) > MAX_EXPORT_PIXELS {
        return Err(ApiError::bad(format!(
            "{:.0} x {:.0} px at {dpi} dpi is more than this server renders ({} megapixels); lower dpi",
            px(lay.width_mm),
            px(lay.height_mm),
            MAX_EXPORT_PIXELS / 1e6
        )));
    }
    let reader = reader(st, &h, &fig).await;
    let fig2 = fig.clone();
    let r = tokio::task::spawn_blocking(move || {
        patina_figure::render(
            &fig2,
            &reader,
            Options {
                dpi: Some(dpi),
                simulate,
            },
        )
    })
    .await
    .map_err(ApiError::internal)?;
    Ok((fig, r, simulate))
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/figures/{f}/preview",
    tag = "figures",
    summary = "A small PNG of the figure (96 dpi unless dpi is given, at most 150)",
    params(("p" = String, Path, description = "Project id"), ("f" = String, Path, description = "Figure id"), RenderQuery),
    responses((status = 200, description = "PNG", content_type = "image/png"), (status = 400, description = "Bad request", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn preview(
    State(st): St,
    c: Caller,
    UrlPath((p, f)): UrlPath<(String, String)>,
    Query(q): Query<RenderQuery>,
) -> ApiResult<Response> {
    let dpi = q.dpi.unwrap_or(96.0).clamp(20.0, 150.0);
    let (_, r, _) = rendered(&st, &c, &p, &f, Some(dpi), q.simulate.as_deref()).await?;
    let png = patina_figure::export::png(&r).map_err(ApiError::internal)?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        png,
    )
        .into_response())
}

#[utoipa::path(
    get,
    path = "/api/v1/projects/{p}/figures/{f}/export",
    tag = "figures",
    summary = "The figure at print resolution as PNG, TIFF or SVG, or its export record as JSON",
    params(("p" = String, Path, description = "Project id"), ("f" = String, Path, description = "Figure id"), RenderQuery),
    responses((status = 200, description = "The file, or JSON (format=json or embed=true)"), (status = 400, description = "Bad request", body = ErrorBody), (status = 404, description = "Not found", body = ErrorBody))
)]
pub(crate) async fn export(
    State(st): St,
    c: Caller,
    UrlPath((p, f)): UrlPath<(String, String)>,
    Query(q): Query<RenderQuery>,
) -> ApiResult<Response> {
    let fmt = q.format.as_deref().unwrap_or("png");
    let record_only = fmt.eq_ignore_ascii_case("json");
    let format = if record_only {
        Format::Png
    } else {
        Format::parse(fmt).map_err(ApiError::bad)?
    };
    if format == Format::Svg && q.simulate.is_some() {
        return Err(ApiError::bad(
            "colour-blindness previews are PNG or TIFF only",
        ));
    }
    let (fig, r, simulate) = rendered(&st, &c, &p, &f, q.dpi, q.simulate.as_deref()).await?;
    let file = format!("{}.{}", fig.file_stem(), format.extension());
    let (_, _, h) = st.visible(&c.user, &p).await?;
    let phi = phi_issues(&st, &p, &h, &fig).await;
    let mut record = edit::sidecar(&fig, &r, format, simulate, Some(file.clone()), phi);
    if record_only {
        if let Some(f) = &q.size_of {
            let f = Format::parse(f).map_err(ApiError::bad)?;
            if f == Format::Svg && q.simulate.is_some() {
                return Err(ApiError::bad(
                    "colour-blindness previews are PNG or TIFF only",
                ));
            }
            record["format"] = json!(f.extension());
            let bytes = patina_figure::export::encode(&r, f).map_err(ApiError::internal)?;
            record["file"] = json!(format!("{}.{}", fig.file_stem(), f.extension()));
            record["mime"] = json!(mime(f));
            record["bytes"] = json!(bytes.len());
        }
        return Ok(Json(record).into_response());
    }
    let bytes = patina_figure::export::encode(&r, format).map_err(ApiError::internal)?;
    st.audit(
        &c.user,
        "figure_export",
        Some(&p),
        Some(&f),
        json!({ "format": format.extension(), "dpi": r.dpi, "width_px": r.width, "height_px": r.height }),
    ).await;
    if q.embed == Some(true) {
        record["mime"] = json!(mime(format));
        record["bytes"] = json!(bytes.len());
        record["file_base64"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes));
        return Ok(Json(record).into_response());
    }
    let disposition = format!("attachment; filename=\"{file}\"");
    Ok((
        [
            (header::CONTENT_TYPE, mime(format).to_owned()),
            (header::CONTENT_DISPOSITION, disposition),
            (header::CACHE_CONTROL, "private, no-store".to_owned()),
        ],
        bytes,
    )
        .into_response())
}

fn mime(f: Format) -> &'static str {
    match f {
        Format::Png => "image/png",
        Format::Tiff => "image/tiff",
        Format::Svg => "image/svg+xml",
    }
}

pub(crate) fn routes() -> Router<Arc<Server>> {
    let base = "/api/v1/projects/{p}/figures";
    Router::new()
        .route(base, get(list).post(create))
        .route(
            &format!("{base}/{{f}}"),
            get(get_one).patch(set).delete(delete),
        )
        .route(&format!("{base}/{{f}}/panels"), post(add_panel))
        .route(
            &format!("{base}/{{f}}/panels/{{panel}}"),
            axum::routing::patch(edit_panel).delete(remove_panel),
        )
        .route(&format!("{base}/{{f}}/preview"), get(preview))
        .route(&format!("{base}/{{f}}/export"), get(export))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_are_chosen_by_name_or_index() {
        let names = vec!["DAPI".to_owned(), "CD8".to_owned(), "PanCK".to_owned()];
        let d = ChannelDisplay {
            color: [255, 255, 255],
            min: 0.0,
            max: 255.0,
            gamma: 1.0,
            visible: true,
        };
        let mut shown = vec![d; 3];
        show_only(&names, &mut shown, &json!(["dapi", 2])).unwrap();
        assert_eq!(
            shown.iter().map(|c| c.visible).collect::<Vec<_>>(),
            [true, false, true]
        );
        assert!(show_only(&names, &mut shown, &json!(["CD3"])).is_err());
        assert!(show_only(&names, &mut shown, &json!([7])).is_err());
    }
}
