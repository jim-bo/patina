//! Figure mode (View > Figure mode…): build a multipanel figure from views
//! of one or more slides, with scale bars, inset boxes, panel letters and a
//! colour key, checked against published figure guidance and exported as
//! PNG, TIFF or SVG at a journal's width. The figure engine is
//! `patina-figure`; this file keeps the figure being built, reads slides for
//! it, and draws the window. Every change is a `figure.*` command, so
//! scripts and agents build figures the same way. See `docs/figures.md`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use patina_api::{Command, Extension, Menu, Registry, Viewer};
use patina_core::TileSource;
use patina_figure::export::Format;
use patina_figure::render::Options;
use patina_figure::{
    Corner, Deficiency, Display, Figure, Issue, Letters, Mark, Panel, PixelReader, Pixels,
    SlideRef, check, legend, preset,
};
use serde_json::{Value, json};

use crate::annotate::Edit;

/// Width of the preview in the window, pixels.
const PREVIEW_PX: f64 = 560.0;

/// The figure being built and the window's state.
#[derive(Default)]
pub struct Figures {
    pub figure: Option<Figure>,
    /// The Figure mode window is open.
    pub open: bool,
    /// Slides read this session, by URI, so panels of slides opened from a
    /// project or a server read without opening them again.
    sources: HashMap<String, Arc<dyn TileSource>>,
    /// Goes up on every change, so the window knows to redraw its preview.
    pub revision: u64,
    pub preview: Option<Preview>,
    pub simulate: Option<Deficiency>,
    /// The last export or error, for the window.
    pub status: Option<(bool, String)>,
}

/// A rendered preview, waiting to become a texture.
pub struct Preview {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
    pub texture: Option<egui::TextureHandle>,
}

/// What the app gives this file.
pub trait FigureHost: Viewer {
    fn figures(&mut self) -> &mut Figures;
    fn figures_ref(&self) -> &Figures;
    /// Where figures are kept (`<settings>/figures`), if anywhere.
    fn figure_dir(&self) -> Option<PathBuf>;
    /// The open slide's URI, when known, and its source.
    fn open_slide_source(&self) -> Option<(Option<String>, Arc<dyn TileSource>)>;
}

/// Where a host keeps its figures.
pub fn folder(config_dir: &Path) -> PathBuf {
    config_dir.join("figures")
}

fn slug(s: &str) -> String {
    let s: String = s
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_owned();
    if s.is_empty() { "figure".into() } else { s }
}

// ---------------------------------------------------------------- reading

/// Reads panels from the sources a host has open or can open.
struct Reader<'a> {
    sources: &'a HashMap<String, Arc<dyn TileSource>>,
}

impl Reader<'_> {
    fn source(&self, slide: &SlideRef) -> Result<Arc<dyn TileSource>, String> {
        if let Some(s) = self.sources.get(&slide.uri) {
            return Ok(s.clone());
        }
        crate::project::open_uri(&slide.uri)
    }
}

impl PixelReader for Reader<'_> {
    fn read(
        &self,
        slide: &SlideRef,
        region: [f64; 4],
        width: u32,
        height: u32,
    ) -> Result<Pixels, String> {
        let src = self.source(slide)?;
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

/// Render the host's figure.
fn render_with<H: FigureHost + ?Sized>(
    h: &mut H,
    fig: &Figure,
    opts: Options,
) -> patina_figure::Rendered {
    // Slides that are open now read through their open source.
    if let Some((Some(uri), src)) = h.open_slide_source() {
        h.figures().sources.entry(uri).or_insert(src);
    }
    let f = h.figures_ref();
    let reader = Reader {
        sources: &f.sources,
    };
    patina_figure::render(fig, &reader, opts)
}

// ---------------------------------------------------------------- state

fn figure<H: FigureHost + ?Sized>(h: &mut H) -> Result<&mut Figure, String> {
    h.figures()
        .figure
        .as_mut()
        .ok_or_else(|| "no figure: start one with figure.new or figure.add".to_owned())
}

/// Issues found without reading pixels, plus enlarged panels.
fn issues(fig: &Figure) -> Vec<Issue> {
    check::check(fig)
}

fn summary(fig: &Figure) -> Value {
    let lay = patina_figure::layout(fig);
    let panels: Vec<Value> = fig
        .panels
        .iter()
        .enumerate()
        .zip(&lay.panels)
        .map(|((i, p), placed)| {
            json!({
                "id": p.id,
                "letter": fig.letter(i),
                "slide": p.slide.name,
                "slide_id": p.slide.id,
                "region": p.region,
                "caption": p.caption,
                "inset_of": p.inset_of,
                "group": p.group,
                "scale_bar": p.scale_bar.show,
                "kind": if p.display.is_rgb() { "brightfield" } else { "channels" },
                "channels": p.display.visible().iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
                "marks": p.marks.len(),
                "placed_mm": [placed.x, placed.y, placed.w, placed.h],
            })
        })
        .collect();
    let iss = issues(fig);
    json!({
        "name": fig.name,
        "width_mm": lay.width_mm,
        "height_mm": (lay.height_mm * 100.0).round() / 100.0,
        "columns": fig.columns,
        "gutter_mm": fig.gutter_mm,
        "dpi": fig.dpi,
        "font_pt": fig.font_pt,
        "letter_pt": fig.letter_pt,
        "letters": fig.letters,
        "panels": panels,
        "issues": iss,
        "legend": legend::legend(fig, None),
    })
}

/// Save the figure where the host keeps figures (a no-op without one).
fn autosave<H: FigureHost + ?Sized>(h: &mut H) -> Result<Option<PathBuf>, String> {
    let Some(dir) = h.figure_dir() else {
        return Ok(None);
    };
    let Some(fig) = h.figures_ref().figure.clone() else {
        return Ok(None);
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let f = dir.join(format!("{}.json", slug(&fig.name)));
    let text = serde_json::to_string_pretty(&fig).map_err(|e| e.to_string())?;
    std::fs::write(&f, text).map_err(|e| format!("{}: {e}", f.display()))?;
    Ok(Some(f))
}

/// After a change: bump the revision, save, redraw the preview.
fn changed<H: FigureHost + ?Sized>(h: &mut H) -> Result<Value, String> {
    h.figures().revision += 1;
    autosave(h)?;
    refresh_preview(h);
    let fig = h.figures_ref().figure.clone().ok_or("no figure")?;
    Ok(summary(&fig))
}

/// Render the preview when the window is open.
fn refresh_preview<H: FigureHost + ?Sized>(h: &mut H) {
    if !h.figures_ref().open {
        return;
    }
    let Some(fig) = h.figures_ref().figure.clone() else {
        h.figures().preview = None;
        return;
    };
    if fig.panels.is_empty() {
        h.figures().preview = None;
        return;
    }
    let dpi = PREVIEW_PX / fig.width_mm * patina_figure::layout::MM_PER_INCH;
    let simulate = h.figures_ref().simulate;
    let r = render_with(
        h,
        &fig,
        Options {
            dpi: Some(dpi),
            simulate,
        },
    );
    let pm = r.pixmap();
    let f = h.figures();
    f.preview = Some(Preview {
        size: [pm.width() as usize, pm.height() as usize],
        rgba: pm.data().to_vec(),
        texture: None,
    });
}

// ---------------------------------------------------------------- args

fn color_arg(v: &Value) -> Result<Option<[u8; 3]>, String> {
    let Some(s) = v.as_str() else {
        return Ok(None);
    };
    let s = s.trim().trim_start_matches('#');
    let named = match s {
        "black" => Some([0, 0, 0]),
        "white" => Some([255, 255, 255]),
        "yellow" => Some([255, 221, 0]),
        "cyan" => Some([0, 220, 255]),
        "magenta" => Some([255, 0, 255]),
        _ => None,
    };
    if named.is_some() {
        return Ok(named);
    }
    if s.len() != 6 {
        return Err(format!(
            "colour is #rrggbb or black, white, yellow, cyan, magenta, not {s}"
        ));
    }
    let p = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| e.to_string());
    Ok(Some([p(0)?, p(2)?, p(4)?]))
}

fn rect_arg(v: &Value, what: &str) -> Result<Option<[f64; 4]>, String> {
    let Some(a) = v.as_array() else {
        return Ok(None);
    };
    let n: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
    if n.len() != 4 || n[2] <= 0.0 || n[3] <= 0.0 {
        return Err(format!(
            "{what} is [x, y, width, height] in level-0 pixels, width and height above 0"
        ));
    }
    Ok(Some([n[0], n[1], n[2], n[3]]))
}

fn panel_index<H: FigureHost + ?Sized>(h: &mut H, args: &Value) -> Result<usize, String> {
    let fig = figure(h)?;
    match args["panel"].as_str() {
        Some(k) => fig.find(k).ok_or_else(|| format!("no panel {k}")),
        None => fig
            .panels
            .len()
            .checked_sub(1)
            .ok_or_else(|| "the figure has no panels".into()),
    }
}

// ---------------------------------------------------------------- ops

/// The open slide as a figure panel source, and the displayed region.
fn current_view<H: FigureHost + ?Sized>(
    h: &mut H,
) -> Result<(SlideRef, [f64; 4], Display), String> {
    let info = h.slide_info().cloned().ok_or("no slide open")?;
    let (uri, src) = h.open_slide_source().ok_or("no slide open")?;
    // A slide with no URI (opened from memory) is still readable this
    // session through its source.
    let uri = uri.unwrap_or_else(|| format!("session:{}", info.name));
    h.figures().sources.insert(uri.clone(), src);
    let vp = h.viewport().ok_or("no view yet")?;
    let r = vp.visible_slide_rect(h.canvas());
    let (w, ht) = (info.width() as f64, info.height() as f64);
    let x0 = r.min.x.clamp(0.0, w);
    let y0 = r.min.y.clamp(0.0, ht);
    let x1 = r.max.x.clamp(0.0, w);
    let y1 = r.max.y.clamp(0.0, ht);
    if x1 - x0 < 1.0 || y1 - y0 < 1.0 {
        return Err("the view shows no part of the slide".into());
    }
    let display = if info.channels.is_rgb() {
        Display::Rgb {
            adjust: h.display_adjust(),
        }
    } else {
        let names = match &info.channels {
            patina_core::Channels::Multi { channels, .. } => {
                channels.iter().map(|c| c.name.clone()).collect()
            }
            patina_core::Channels::Rgb => Vec::new(),
        };
        Display::Channels {
            names,
            channels: h.channel_displays(),
        }
    };
    let slide = SlideRef {
        uri,
        name: info.name.clone(),
        id: h.open_project_slide_id(),
        width: info.width(),
        height: info.height(),
        microns_per_pixel: info.microns_per_pixel,
    };
    Ok((slide, [x0, y0, x1 - x0, y1 - y0], display))
}

fn new_figure<H: FigureHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let name = args["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Figure 1");
    h.figures().figure = Some(Figure::new(name));
    h.figures().open = true;
    set(h, args)
}

fn ensure_figure<H: FigureHost + ?Sized>(h: &mut H) {
    if h.figures_ref().figure.is_none() {
        h.figures().figure = Some(Figure::new("Figure 1"));
    }
}

fn add<H: FigureHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let (slide, view, display) = current_view(h)?;
    let region = rect_arg(&args["region"], "region")?.unwrap_or(view);
    ensure_figure(h);
    let fig = figure(h)?;
    let mut p = Panel::new(fig.next_id(), slide, region, display);
    p.caption = args["caption"].as_str().unwrap_or("").to_owned();
    p.group = args["group"]
        .as_str()
        .filter(|g| !g.is_empty())
        .map(str::to_owned);
    fig.panels.push(p);
    changed(h)
}

fn inset<H: FigureHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    // The region: given, or the selected annotation's bounds.
    let region = match rect_arg(&args["region"], "region")? {
        Some(r) => r,
        None => {
            let a = h
                .annotations()
                .and_then(|a| a.selected().next().map(|a| a.shape.bounds()))
                .ok_or("select a rectangle (or any annotation) to magnify, or pass region")?;
            [a[0], a[1], (a[2] - a[0]).max(1.0), (a[3] - a[1]).max(1.0)]
        }
    };
    let open_uri = h.open_slide_source().and_then(|(u, _)| u);
    let fig = figure(h)?;
    let parent = match args["parent"].as_str() {
        Some(k) => fig.find(k).ok_or_else(|| format!("no panel {k}"))?,
        None => (0..fig.panels.len())
            .rev()
            .find(|&i| {
                let p = &fig.panels[i];
                p.inset_of.is_none() && open_uri.as_deref().is_none_or(|u| u == p.slide.uri)
            })
            .ok_or("no panel of the open slide to put an inset on; add the overview first")?,
    };
    let base = fig.panels[parent].clone();
    let mut p = Panel::new(
        fig.next_id(),
        base.slide.clone(),
        region,
        base.display.clone(),
    );
    p.inset_of = Some(base.id.clone());
    p.caption = args["caption"].as_str().unwrap_or("").to_owned();
    p.color = color_arg(&args["color"])?;
    p.group = base.group.clone();
    // Right after its parent and any insets it already has.
    let mut at = parent + 1;
    while at < fig.panels.len() && fig.panels[at].inset_of.as_deref() == Some(base.id.as_str()) {
        at += 1;
    }
    fig.panels.insert(at, p);
    changed(h)
}

fn set<H: FigureHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    ensure_figure(h);
    let fig = figure(h)?;
    if let Some(n) = args["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        fig.name = n.to_owned();
    }
    if let Some(p) = args["preset"].as_str() {
        fig.width_mm = preset(p)
            .ok_or_else(|| {
                let ids: Vec<&str> = patina_figure::PRESETS.iter().map(|p| p.id).collect();
                format!("preset is one of {}", ids.join(", "))
            })?
            .width_mm;
    }
    if let Some(w) = args["width_mm"].as_f64() {
        if !(20.0..=500.0).contains(&w) {
            return Err("width_mm is between 20 and 500".into());
        }
        fig.width_mm = w;
    }
    if let Some(c) = args["columns"].as_u64() {
        fig.columns = c.clamp(1, 8) as u32;
    }
    if let Some(g) = args["gutter_mm"].as_f64() {
        fig.gutter_mm = g.clamp(0.0, 20.0);
    }
    if let Some(d) = args["dpi"].as_f64() {
        if !(72.0..=1200.0).contains(&d) {
            return Err("dpi is between 72 and 1200".into());
        }
        fig.dpi = d;
    }
    if let Some(p) = args["font_pt"].as_f64() {
        fig.font_pt = p.clamp(4.0, 24.0);
    }
    if let Some(p) = args["letter_pt"].as_f64() {
        fig.letter_pt = p.clamp(4.0, 36.0);
    }
    if let Some(l) = args["letters"].as_str() {
        fig.letters = Letters::parse(l)?;
    }
    changed(h)
}

fn panel<H: FigureHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let i = panel_index(h, args)?;
    let view = if args["from_view"].as_bool() == Some(true) {
        Some(current_view(h)?)
    } else {
        None
    };
    let fig = figure(h)?;
    let letter = fig.letter(i);
    let p = &mut fig.panels[i];
    if let Some(c) = args["caption"].as_str() {
        p.caption = c.to_owned();
    }
    if let Some(b) = args["show_caption"].as_bool() {
        p.show_caption = b;
    }
    if let Some(b) = args["channel_key"].as_bool() {
        p.channel_key = b;
    }
    if let Some(g) = args.get("group") {
        p.group = g.as_str().filter(|g| !g.is_empty()).map(str::to_owned);
    }
    if let Some(b) = args["scale_bar"].as_bool() {
        p.scale_bar.show = b;
    }
    if let Some(v) = args.get("scale_bar_um") {
        p.scale_bar.length_um = v.as_f64().filter(|l| *l > 0.0);
    }
    if let Some(s) = args["scale_bar_position"].as_str() {
        p.scale_bar.position = Corner::parse(s)?;
    }
    if args.get("color").is_some() {
        p.color = color_arg(&args["color"])?;
    }
    if let Some(r) = rect_arg(&args["region"], "region")? {
        p.region = r;
    }
    if let Some((slide, region, display)) = view {
        if slide.uri != p.slide.uri {
            return Err(format!(
                "panel {letter} is of {}, not the open slide",
                p.slide.name
            ));
        }
        if rect_arg(&args["region"], "region")?.is_none() {
            p.region = region;
        }
        p.display = display;
    }
    changed(h)
}

fn remove<H: FigureHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let i = panel_index(h, args)?;
    let fig = figure(h)?;
    let gone = fig.panels.remove(i);
    // Its insets become plain panels.
    for p in &mut fig.panels {
        if p.inset_of.as_deref() == Some(gone.id.as_str()) {
            p.inset_of = None;
        }
    }
    changed(h)
}

fn move_panel<H: FigureHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let i = panel_index(h, args)?;
    let fig = figure(h)?;
    let n = fig.panels.len();
    let to = match (args["to"].as_u64(), args["by"].as_i64()) {
        (Some(t), _) => (t.max(1) as usize - 1).min(n - 1),
        (None, Some(b)) => (i as i64 + b).clamp(0, n as i64 - 1) as usize,
        _ => return Err("pass to (a position from 1) or by (-1 earlier, 1 later)".into()),
    };
    let p = fig.panels.remove(i);
    fig.panels.insert(to, p);
    changed(h)
}

fn mark<H: FigureHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let i = panel_index(h, args)?;
    let color = color_arg(&args["color"])?;
    let fig = figure(h)?;
    let p = &mut fig.panels[i];
    if args["clear"].as_bool() == Some(true) {
        p.marks.clear();
        return changed(h);
    }
    let default = if p.display.is_rgb() {
        [0, 0, 0]
    } else {
        [255, 255, 255]
    };
    let color = color.unwrap_or(default);
    let m = if let Some(a) = args["arrow"].as_array() {
        let n: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
        if n.len() != 4 {
            return Err("arrow is [x0, y0, x1, y1] in level-0 pixels, pointing at x1, y1".into());
        }
        Mark::Arrow {
            from: [n[0], n[1]],
            to: [n[2], n[3]],
            color,
        }
    } else if let Some(r) = rect_arg(&args["box"], "box")? {
        Mark::Box { rect: r, color }
    } else if let Some(t) = args["text"].as_str() {
        let at: Vec<f64> = args["at"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_f64)
            .collect();
        if at.len() != 2 {
            return Err("text needs at: [x, y] in level-0 pixels".into());
        }
        Mark::Text {
            at: [at[0], at[1]],
            text: t.to_owned(),
            color,
        }
    } else {
        return Err("pass arrow, box or text (with at), or clear".into());
    };
    p.marks.push(m);
    changed(h)
}

fn export<H: FigureHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let path = args["path"].as_str().ok_or("path is required")?.to_owned();
    let format = match args["format"].as_str() {
        Some(f) => Format::parse(f)?,
        None => Format::of_path(&path)
            .ok_or("give the file a .png, .tif or .svg extension, or pass format")?,
    };
    let simulate = args["simulate"]
        .as_str()
        .map(Deficiency::parse)
        .transpose()?;
    let fig = h.figures_ref().figure.clone().ok_or("no figure")?;
    if fig.panels.is_empty() {
        return Err("the figure has no panels".into());
    }
    let dpi = args["dpi"].as_f64();
    let r = render_with(h, &fig, Options { dpi, simulate });
    let bytes = patina_figure::export::encode(&r, format)?;
    let mut path = PathBuf::from(&path);
    if path.extension().is_none() {
        path.set_extension(format.extension());
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut iss = issues(&fig);
    iss.extend(check::check_rendered(&fig, &r));
    let leg = legend::legend(&fig, Some(&r));
    let methods = legend::methods(&fig, Some(&r));
    // The figure, how each panel came out, and the text: enough to make
    // the figure again and to audit it.
    let sidecar = path.with_extension(format!("{}.json", format.extension()));
    let side = json!({
        "figure": fig,
        "file": path.file_name().map(|n| n.to_string_lossy().into_owned()),
        "width_px": r.width,
        "height_px": r.height,
        "dpi": r.dpi,
        "simulate": simulate.map(Deficiency::name),
        "panels": r.info,
        "issues": iss,
        "legend": leg,
        "methods": methods,
    });
    std::fs::write(
        &sidecar,
        serde_json::to_string_pretty(&side).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("{}: {e}", sidecar.display()))?;
    let msg = format!(
        "Saved {} ({} x {} px, {:.0} x {:.0} mm at {} dpi)",
        path.display(),
        r.width,
        r.height,
        r.layout.width_mm,
        r.layout.height_mm,
        r.dpi
    );
    h.figures().status = Some((true, msg.clone()));
    h.notify(msg);
    Ok(json!({
        "path": path.display().to_string(),
        "sidecar": sidecar.display().to_string(),
        "format": format.extension(),
        "width_px": r.width,
        "height_px": r.height,
        "width_mm": r.layout.width_mm,
        "height_mm": (r.layout.height_mm * 100.0).round() / 100.0,
        "dpi": r.dpi,
        "panels": r.info,
        "issues": iss,
        "legend": leg,
        "methods": methods,
    }))
}

fn render_cmd<H: FigureHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let fig = h.figures_ref().figure.clone().ok_or("no figure")?;
    let dpi = args["dpi"].as_f64().unwrap_or(96.0).clamp(20.0, 300.0);
    let simulate = args["simulate"]
        .as_str()
        .map(Deficiency::parse)
        .transpose()?;
    let r = render_with(
        h,
        &fig,
        Options {
            dpi: Some(dpi),
            simulate,
        },
    );
    let png = patina_figure::export::png(&r)?;
    Ok(json!({
        "png_base64": base64::engine::general_purpose::STANDARD.encode(png),
        "width_px": r.width,
        "height_px": r.height,
        "panels": r.info,
    }))
}

fn saved(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            let f: Figure = serde_json::from_str(&text).ok()?;
            Some((f.name, e.path()))
        })
        .collect();
    out.sort();
    out
}

fn open_saved<H: FigureHost + ?Sized>(h: &mut H, args: &Value) -> Result<Value, String> {
    let key = args["name"]
        .as_str()
        .or(args["path"].as_str())
        .ok_or("name or path is required")?;
    let path = match h.figure_dir() {
        Some(dir) => saved(&dir)
            .into_iter()
            .find(|(n, _)| n == key)
            .map(|(_, p)| p)
            .unwrap_or_else(|| PathBuf::from(key)),
        None => PathBuf::from(key),
    };
    let text =
        std::fs::read_to_string(&path).map_err(|_| format!("no figure {key} (figure.list)"))?;
    // A figure file, or an export's sidecar.
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{key}: {e}"))?;
    let fig: Figure = serde_json::from_value(if v.get("figure").is_some() {
        v["figure"].clone()
    } else {
        v
    })
    .map_err(|e| format!("{key}: {e}"))?;
    h.figures().figure = Some(fig);
    h.figures().open = true;
    changed(h)
}

/// `figure.<op>`.
pub fn run<H: FigureHost + ?Sized>(h: &mut H, op: &str, args: &Value) -> Result<Value, String> {
    let out = match op {
        "mode" => {
            let close = args["close"].as_bool() == Some(true);
            h.figures().open = !close;
            if close {
                h.figures().preview = None;
                return Ok(json!({ "open": false }));
            }
            ensure_figure(h);
            refresh_preview(h);
            let fig = h.figures_ref().figure.clone().ok_or("no figure")?;
            Ok(summary(&fig))
        }
        "new" => new_figure(h, args),
        "add" => add(h, args),
        "inset" => inset(h, args),
        "set" => set(h, args),
        "panel" => panel(h, args),
        "remove" => remove(h, args),
        "move" => move_panel(h, args),
        "mark" => mark(h, args),
        "show" => {
            let fig = h.figures_ref().figure.clone().ok_or("no figure")?;
            let mut s = summary(&fig);
            s["methods"] = json!(legend::methods(&fig, None));
            Ok(s)
        }
        "check" => {
            let fig = h.figures_ref().figure.clone().ok_or("no figure")?;
            Ok(json!({ "issues": issues(&fig) }))
        }
        "render" => render_cmd(h, args),
        "export" => export(h, args),
        "preview" => {
            h.figures().simulate = args["simulate"]
                .as_str()
                .map(Deficiency::parse)
                .transpose()?;
            h.figures().revision += 1;
            refresh_preview(h);
            Ok(json!({ "simulate": h.figures_ref().simulate.map(Deficiency::name) }))
        }
        "list" => {
            let dir = h.figure_dir().ok_or("figures are not kept here")?;
            let list: Vec<Value> = saved(&dir)
                .into_iter()
                .map(|(n, p)| json!({ "name": n, "path": p.display().to_string() }))
                .collect();
            Ok(json!({ "figures": list, "folder": dir.display().to_string() }))
        }
        "open" => open_saved(h, args),
        _ => Err(format!("unknown figure request {op}")),
    };
    if let Err(e) = &out
        && op != "show"
        && op != "check"
    {
        h.figures().status = Some((false, e.clone()));
    }
    out
}

// ---------------------------------------------------------------- commands

pub struct FigureCommands;

fn panel_schema() -> Value {
    json!({"type": "string", "description": "Panel letter (a, b) or id (p1); defaults to the last panel"})
}

impl Extension for FigureCommands {
    fn name(&self) -> &'static str {
        "figure"
    }

    fn register(&self, r: &mut Registry) {
        r.add(
            Command::with_args(
                "figure.mode",
                "Figure mode…",
                Menu::View,
                json!({"type": "object", "properties": {"close": {"type": "boolean", "description": "Close the window instead"}}}),
                |v, args| v.figure("mode", args),
            )
            .describe("Open Figure mode: the multipanel figure being built, its preview, and checks against figure guidance. Starts an empty figure if there is none. Returns the figure."),
        );
        r.add(
            Command::with_args(
                "figure.add",
                "Add view to figure",
                Menu::View,
                json!({"type": "object", "properties": {
                    "region": {"type": "array", "items": {"type": "number"}, "description": "[x, y, width, height] in level-0 pixels; defaults to what the viewer shows"},
                    "caption": {"type": "string", "description": "What the panel shows, for the legend: stain or markers and tissue"},
                    "group": {"type": "string", "description": "Panels compared with each other share a group; their display settings should match"}
                }}),
                |v, args| v.figure("add", args),
            )
            .needs_slide()
            .describe("Add the open slide's view (or a region of it) as a new panel, with the current brightness/contrast or channel settings. Starts a figure if none is open. Returns the figure with its panels, issues and draft legend."),
        );
        r.add(
            Command::with_args(
                "figure.inset",
                "Add inset from selection",
                Menu::View,
                json!({"type": "object", "properties": {
                    "region": {"type": "array", "items": {"type": "number"}, "description": "[x, y, width, height] in level-0 pixels; defaults to the selected annotation's bounds"},
                    "parent": panel_schema(),
                    "caption": {"type": "string"},
                    "color": {"type": "string", "description": "Box and frame colour, #rrggbb or black, white, yellow, cyan, magenta; defaults to black on brightfield, white on fluorescence"}
                }}),
                |v, args| v.figure("inset", args),
            )
            .needs_slide()
            .describe("Add a magnified panel of a region inside another panel (by default the last panel of the open slide). A box in the inset's colour marks the region on the parent, and the inset gets a frame in the same colour."),
        );
        r.add(
            Command::with_args(
                "figure.new",
                "New figure",
                Menu::View,
                json!({"type": "object", "properties": {
                    "name": {"type": "string"},
                    "preset": {"type": "string", "description": "single (89 mm), one-half (120 mm), one-half-wide (136 mm), double (183 mm), a4 (170 mm), letter (165 mm)"},
                    "width_mm": {"type": "number"},
                    "columns": {"type": "integer", "description": "Panels per row"},
                    "dpi": {"type": "number"}
                }}),
                |v, args| v.figure("new", args),
            )
            .hidden()
            .describe("Start a new, empty figure (the current one stays saved). Defaults: double column (183 mm), 2 panels a row, 300 dpi, 7 pt text, 8 pt letters."),
        );
        r.add(
            Command::with_args(
                "figure.set",
                "Figure settings",
                Menu::View,
                json!({"type": "object", "properties": {
                    "name": {"type": "string"},
                    "preset": {"type": "string"},
                    "width_mm": {"type": "number"},
                    "columns": {"type": "integer"},
                    "gutter_mm": {"type": "number"},
                    "dpi": {"type": "number"},
                    "font_pt": {"type": "number", "description": "Scale bar labels, colour keys, captions"},
                    "letter_pt": {"type": "number"},
                    "letters": {"type": "string", "enum": ["lower", "upper", "none"]}
                }}),
                |v, args| v.figure("set", args),
            )
            .hidden()
            .describe("Change the figure's page width, columns, gutter, resolution, text sizes or letter style."),
        );
        r.add(
            Command::with_args(
                "figure.panel",
                "Change figure panel",
                Menu::View,
                json!({"type": "object", "properties": {
                    "panel": panel_schema(),
                    "caption": {"type": "string"},
                    "show_caption": {"type": "boolean", "description": "Write the caption on the panel, top right"},
                    "channel_key": {"type": "boolean", "description": "Write the visible channels' names in their colours on the panel"},
                    "group": {"type": "string", "description": "Empty to leave the group"},
                    "scale_bar": {"type": "boolean"},
                    "scale_bar_um": {"type": ["number", "null"], "description": "Scale bar length in µm; null picks one"},
                    "scale_bar_position": {"type": "string", "enum": ["bottom-right", "bottom-left", "top-right", "top-left"]},
                    "color": {"type": "string", "description": "Inset box and frame colour"},
                    "region": {"type": "array", "items": {"type": "number"}},
                    "from_view": {"type": "boolean", "description": "Take the region and display settings from the viewer (same slide)"}
                }}),
                |v, args| v.figure("panel", args),
            )
            .hidden()
            .describe("Change one panel: caption, group, scale bar, inset colour, region, or take its region and display settings from the open view."),
        );
        r.add(
            Command::with_args(
                "figure.remove",
                "Remove figure panel",
                Menu::View,
                json!({"type": "object", "properties": {"panel": panel_schema()}}),
                |v, args| v.figure("remove", args),
            )
            .hidden()
            .describe("Remove a panel. Its insets stay as plain panels."),
        );
        r.add(
            Command::with_args(
                "figure.move",
                "Move figure panel",
                Menu::View,
                json!({"type": "object", "properties": {
                    "panel": panel_schema(),
                    "to": {"type": "integer", "description": "New position, from 1"},
                    "by": {"type": "integer", "description": "-1 one earlier, 1 one later"}
                }}),
                |v, args| v.figure("move", args),
            )
            .hidden()
            .describe("Move a panel; letters follow the new order."),
        );
        r.add(
            Command::with_args(
                "figure.mark",
                "Mark figure panel",
                Menu::View,
                json!({"type": "object", "properties": {
                    "panel": panel_schema(),
                    "arrow": {"type": "array", "items": {"type": "number"}, "description": "[x0, y0, x1, y1] level-0 pixels; the head is at x1, y1"},
                    "box": {"type": "array", "items": {"type": "number"}, "description": "[x, y, width, height] level-0 pixels"},
                    "text": {"type": "string"},
                    "at": {"type": "array", "items": {"type": "number"}, "description": "[x, y] for text"},
                    "color": {"type": "string"},
                    "clear": {"type": "boolean", "description": "Remove the panel's marks"}
                }}),
                |v, args| v.figure("mark", args),
            )
            .hidden()
            .describe("Point at a feature on a panel with an arrow, a box or a short label, in slide coordinates. Keep marks to the key features."),
        );
        r.add(
            Command::with_args(
                "figure.export",
                "Export figure…",
                Menu::View,
                json!({"type": "object", "properties": {
                    "path": {"type": "string", "description": "File to write: .png, .tif or .svg"},
                    "format": {"type": "string", "enum": ["png", "tiff", "svg"]},
                    "dpi": {"type": "number", "description": "Defaults to the figure's (300)"},
                    "simulate": {"type": "string", "enum": ["deuteranopia", "protanopia", "tritanopia", "greyscale"], "description": "Export as a reader with this colour vision sees it (PNG and TIFF)"}
                }, "required": ["path"]}),
                |v, args| v.figure("export", args),
            )
            .hidden()
            .describe("Render the figure from the original slides and write it, plus a .json sidecar with the figure, each panel's resolution, the checks, and draft legend and methods text. Returns the same."),
        );
        r.add(
            Command::with_args(
                "figure.show",
                "Show figure",
                Menu::View,
                json!({"type": "object", "properties": {}}),
                |v, args| v.figure("show", args),
            )
            .read_only()
            .hidden()
            .describe("The figure: settings, panels with their letters, slides, regions and placement in mm, issues, draft legend and methods."),
        );
        r.add(
            Command::with_args(
                "figure.check",
                "Check figure",
                Menu::View,
                json!({"type": "object", "properties": {}}),
                |v, args| v.figure("check", args),
            )
            .read_only()
            .hidden()
            .describe("Check the figure against published figure guidance (Jambor et al. 2021; QUAREP-LiMi checklists): scale bars, insets, colour-blind safe colours, matching display settings for compared panels, resolution, text size."),
        );
        r.add(
            Command::with_args(
                "figure.render",
                "Render figure preview",
                Menu::View,
                json!({"type": "object", "properties": {
                    "dpi": {"type": "number", "description": "20 to 300, default 96"},
                    "simulate": {"type": "string", "enum": ["deuteranopia", "protanopia", "tritanopia", "greyscale"]}
                }}),
                |v, args| v.figure("render", args),
            )
            .read_only()
            .hidden()
            .describe("Render the figure as a base64 PNG to look at, optionally as a colour-blind reader sees it."),
        );
        r.add(
            Command::with_args(
                "figure.preview",
                "Preview figure colour vision",
                Menu::View,
                json!({"type": "object", "properties": {
                    "simulate": {"type": "string", "enum": ["deuteranopia", "protanopia", "tritanopia", "greyscale"], "description": "Omit for normal colour vision"}
                }}),
                |v, args| v.figure("preview", args),
            )
            .read_only()
            .hidden()
            .describe("Show the Figure mode preview as a reader with this colour vision sees it."),
        );
        r.add(
            Command::with_args(
                "figure.list",
                "List figures",
                Menu::View,
                json!({"type": "object", "properties": {}}),
                |v, args| v.figure("list", args),
            )
            .read_only()
            .hidden()
            .describe("The figures kept on this computer."),
        );
        r.add(
            Command::with_args(
                "figure.open",
                "Open figure",
                Menu::View,
                json!({"type": "object", "properties": {
                    "name": {"type": "string", "description": "As figure.list gives it"},
                    "path": {"type": "string", "description": "A figure file or an export's .json sidecar"}
                }}),
                |v, args| v.figure("open", args),
            )
            .hidden()
            .describe("Open a kept figure, or the figure behind an exported file's sidecar, to change or export it again."),
        );
    }
}

// ---------------------------------------------------------------- window

/// The Figure mode window.
pub fn window(ctx: &egui::Context, f: &mut Figures, pending: &mut Vec<Edit>) {
    if !f.open {
        return;
    }
    // The preview becomes a texture once per change.
    if let Some(p) = &mut f.preview
        && p.texture.is_none()
    {
        let img = egui::ColorImage::from_rgba_unmultiplied(p.size, &p.rgba);
        p.texture = Some(ctx.load_texture("figure-preview", img, egui::TextureOptions::LINEAR));
    }
    let mut open = true;
    crate::dialog::window("Figure mode", ctx)
        .open(&mut open)
        .pivot(egui::Align2::RIGHT_TOP)
        .default_pos(ctx.content_rect().right_top() + egui::vec2(-16.0, 80.0))
        .default_width(PREVIEW_PX as f32 + 24.0)
        .resizable(false)
        .show(ctx, |ui| {
            let Some(fig) = &f.figure else {
                ui.weak("No figure yet.");
                return;
            };
            egui::Grid::new("figure-settings").num_columns(4).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Width");
                let current = patina_figure::preset_of_width(fig.width_mm)
                    .map_or_else(|| format!("{} mm", fig.width_mm), |p| p.label.to_owned());
                egui::ComboBox::from_id_salt("figure-width").selected_text(current).show_ui(ui, |ui| {
                    for p in patina_figure::PRESETS {
                        if ui.selectable_label((p.width_mm - fig.width_mm).abs() < 0.05, p.label).clicked() {
                            pending.push(("figure.set", json!({ "preset": p.id })));
                        }
                    }
                });
                ui.label("Per row");
                egui::ComboBox::from_id_salt("figure-columns").selected_text(fig.columns.to_string()).show_ui(ui, |ui| {
                    for c in 1..=4u32 {
                        if ui.selectable_label(c == fig.columns, c.to_string()).clicked() {
                            pending.push(("figure.set", json!({ "columns": c })));
                        }
                    }
                });
                ui.end_row();
                ui.label("Resolution");
                egui::ComboBox::from_id_salt("figure-dpi").selected_text(format!("{} dpi", fig.dpi)).show_ui(ui, |ui| {
                    for d in [300.0, 600.0] {
                        if ui.selectable_label((d - fig.dpi).abs() < 0.5, format!("{d} dpi")).clicked() {
                            pending.push(("figure.set", json!({ "dpi": d })));
                        }
                    }
                });
                ui.label("Letters");
                egui::ComboBox::from_id_salt("figure-letters")
                    .selected_text(match fig.letters {
                        Letters::Lower => "a, b, c",
                        Letters::Upper => "A, B, C",
                        Letters::None => "None",
                    })
                    .show_ui(ui, |ui| {
                        for (l, s) in [("lower", "a, b, c"), ("upper", "A, B, C"), ("none", "None")] {
                            if ui.selectable_label(false, s).clicked() {
                                pending.push(("figure.set", json!({ "letters": l })));
                            }
                        }
                    });
                ui.end_row();
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add(crate::theme::primary_button("Add current view")).clicked() {
                    pending.push(("figure.add", json!({})));
                }
                if ui
                    .button("Add inset from selection")
                    .on_hover_text("Select a rectangle on the slide: it becomes a magnified panel, boxed on its overview")
                    .clicked()
                {
                    pending.push(("figure.inset", json!({})));
                }
            });
            ui.add_space(4.0);
            match &f.preview {
                Some(Preview { texture: Some(t), size, .. }) => {
                    let w = PREVIEW_PX as f32;
                    let h = w * size[1] as f32 / size[0] as f32;
                    ui.add(egui::Image::new((t.id(), egui::vec2(w, h))).alt_text("Figure preview"));
                }
                _ => {
                    ui.weak("Open a slide, frame what you want to show, and add it as a panel.");
                }
            }
            ui.horizontal(|ui| {
                ui.label("Preview as");
                let current = f.simulate.map_or("Normal colour vision", |d| match d {
                    Deficiency::Deuteranopia => "Deuteranopia",
                    Deficiency::Protanopia => "Protanopia",
                    Deficiency::Tritanopia => "Tritanopia",
                    Deficiency::Greyscale => "Greyscale",
                });
                egui::ComboBox::from_id_salt("figure-simulate").selected_text(current).show_ui(ui, |ui| {
                    if ui.selectable_label(f.simulate.is_none(), "Normal colour vision").clicked() {
                        pending.push(("figure.preview", json!({})));
                    }
                    for d in Deficiency::ALL {
                        if ui.selectable_label(f.simulate == Some(d), d.name()).clicked() {
                            pending.push(("figure.preview", json!({ "simulate": d.name() })));
                        }
                    }
                });
            });
            ui.separator();
            for (i, p) in fig.panels.iter().enumerate() {
                let letter = fig.letter(i);
                ui.horizontal(|ui| {
                    ui.strong(format!("({letter})"));
                    let what = if p.caption.is_empty() { p.slide.name.as_str() } else { p.caption.as_str() };
                    let mut label = what.to_owned();
                    if let Some(parent) = p.inset_of.as_deref().and_then(|k| fig.find(k)) {
                        label.push_str(&format!(" — inset of ({})", fig.letter(parent)));
                    }
                    ui.label(label);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Remove").clicked() {
                            pending.push(("figure.remove", json!({ "panel": p.id })));
                        }
                        if ui.small_button("Later").clicked() {
                            pending.push(("figure.move", json!({ "panel": p.id, "by": 1 })));
                        }
                        if ui.small_button("Earlier").clicked() {
                            pending.push(("figure.move", json!({ "panel": p.id, "by": -1 })));
                        }
                        let mut bar = p.scale_bar.show;
                        if ui.checkbox(&mut bar, "Scale bar").changed() {
                            pending.push(("figure.panel", json!({ "panel": p.id, "scale_bar": bar })));
                        }
                    });
                });
                let id = egui::Id::unique(("figure-caption", &p.id));
                let mut text = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_else(|| p.caption.clone());
                let r = ui.add(
                    egui::TextEdit::singleline(&mut text)
                        .hint_text("Caption: stain or markers, tissue")
                        .desired_width(PREVIEW_PX as f32),
                );
                if r.changed() {
                    ui.data_mut(|d| d.insert_temp(id, text.clone()));
                }
                if r.lost_focus() && text != p.caption {
                    pending.push(("figure.panel", json!({ "panel": p.id, "caption": text })));
                    ui.data_mut(|d| d.remove::<String>(id));
                }
            }
            let iss = check::check(fig);
            if !iss.is_empty() {
                ui.separator();
                ui.label("Checks");
                egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                    for i in &iss {
                        let colour = match i.level {
                            patina_figure::Level::Error => crate::theme::tokens::ERROR,
                            patina_figure::Level::Warning => crate::theme::tokens::WARNING,
                            patina_figure::Level::Info => ui.visuals().weak_text_color(),
                        };
                        let who = i.panel.as_deref().map(|p| format!("({p}) ")).unwrap_or_default();
                        ui.colored_label(colour, format!("{who}{}", i.message));
                    }
                });
            }
            if let Some((ok, msg)) = &f.status {
                let colour = if *ok { crate::theme::tokens::SUCCESS } else { crate::theme::tokens::WARNING };
                ui.colored_label(colour, msg);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for (label, ext) in [("Export PNG…", "png"), ("Export TIFF…", "tif"), ("Export SVG…", "svg")] {
                    if ui.add_enabled(!fig.panels.is_empty(), egui::Button::new(label)).clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .set_file_name(format!("{}.{ext}", slug(&fig.name)))
                            .add_filter(ext, &[ext])
                            .save_file()
                    {
                        pending.push(("figure.export", json!({ "path": path.display().to_string() })));
                    }
                }
            });
        });
    if !open {
        pending.push(("figure.mode", json!({ "close": true })));
    }
}
