//! The slide viewer: a canvas that pans and zooms over tiled slides.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use egui::{Color32, Pos2, Rect as ERect, Sense, TextureHandle, TextureOptions, Vec2 as EVec2};
use patina_core::{
    Rect, SlideInfo, SyntheticSource, TileData, TileKey, TileSource, Vec2, Viewport,
};

use crate::loader::TileLoader;

/// Most tile textures kept on the GPU. 512 x 512 RGBA with mipmaps is about
/// 1.4 MB each, so this is roughly 450 MB at worst.
const MAX_TEXTURES: usize = 320;

/// How the app starts.
#[derive(Debug, Default, Clone)]
pub struct StartOptions {
    /// A slide file to open on start.
    pub path: Option<PathBuf>,
    /// Open the generated demo slide on start.
    pub demo: bool,
    /// Zoom relative to "fit whole slide" for the first view.
    pub zoom: Option<f64>,
    /// Save a screenshot here once every visible tile has loaded, then quit.
    /// Used by CI and for documentation.
    pub screenshot: Option<PathBuf>,
}

struct CachedTile {
    texture: TextureHandle,
    last_used: u64,
}

/// One open slide and everything cached for it.
struct OpenSlide {
    source: Arc<dyn TileSource>,
    loader: TileLoader,
    tiles: HashMap<TileKey, CachedTile>,
    failed: HashSet<TileKey>,
    viewport: Option<Viewport>,
    frame: u64,
    first_error: Option<String>,
}

impl OpenSlide {
    fn new(source: Arc<dyn TileSource>, ctx: &egui::Context) -> Self {
        Self {
            loader: TileLoader::new(source.clone(), ctx.clone()),
            source,
            tiles: HashMap::new(),
            failed: HashSet::new(),
            viewport: None,
            frame: 0,
            first_error: None,
        }
    }

    fn info(&self) -> &SlideInfo {
        self.source.info()
    }

    /// Upload tiles that finished loading.
    fn receive(&mut self, ctx: &egui::Context) {
        for (key, result) in self.loader.drain() {
            match result {
                Ok(tile) => {
                    let TileData::Rgba8(px) = &tile.data else {
                        // Encoded tiles arrive with remote sources (Phase 1+).
                        self.failed.insert(key);
                        continue;
                    };
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [tile.width as usize, tile.height as usize],
                        px,
                    );
                    let options = TextureOptions {
                        mipmap_mode: Some(egui::TextureFilter::Linear),
                        ..TextureOptions::LINEAR
                    };
                    let texture = ctx.load_texture(
                        format!("tile-{}-{}-{}", key.level, key.col, key.row),
                        image,
                        options,
                    );
                    self.tiles.insert(
                        key,
                        CachedTile {
                            texture,
                            last_used: self.frame,
                        },
                    );
                }
                Err(e) => {
                    log::warn!("tile {key:?}: {e}");
                    self.first_error.get_or_insert_with(|| e.to_string());
                    self.failed.insert(key);
                }
            }
        }
    }

    /// Drop the least recently drawn textures beyond the budget, keeping the
    /// coarsest level so there is always something to draw.
    fn evict(&mut self) {
        if self.tiles.len() <= MAX_TEXTURES {
            return;
        }
        let coarsest = self.info().coarsest_level();
        let mut keys: Vec<(u64, TileKey)> = self
            .tiles
            .iter()
            .filter(|(k, _)| k.level != coarsest)
            .map(|(k, t)| (t.last_used, *k))
            .collect();
        keys.sort_unstable();
        let excess = self.tiles.len() - MAX_TEXTURES;
        for (_, k) in keys.into_iter().take(excess) {
            self.tiles.remove(&k);
        }
    }
}

pub struct ViewerApp {
    slide: Option<OpenSlide>,
    status: Option<String>,
    options: StartOptions,
    screenshot_requested: bool,
    idle_frames: u32,
}

impl ViewerApp {
    pub fn new(cc: &eframe::CreationContext<'_>, options: StartOptions) -> Self {
        let mut app = Self {
            slide: None,
            status: None,
            options: options.clone(),
            screenshot_requested: false,
            idle_frames: 0,
        };
        if let Some(path) = options.path {
            app.open_path(path, &cc.egui_ctx);
        } else if options.demo {
            app.open_source(Arc::new(SyntheticSource::demo()), &cc.egui_ctx);
        }
        app
    }

    fn open_source(&mut self, source: Arc<dyn TileSource>, ctx: &egui::Context) {
        self.status = None;
        self.slide = Some(OpenSlide::new(source, ctx));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open_path(&mut self, path: PathBuf, ctx: &egui::Context) {
        match patina_slide::open(&path) {
            Ok(source) => self.open_source(source, ctx),
            Err(e) => self.status = Some(format!("Could not open {}: {e}", path.display())),
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn open_path(&mut self, path: PathBuf, _ctx: &egui::Context) {
        self.status = Some(format!(
            "Opening local files is not available in the browser: {}",
            path.display()
        ));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn pick_file(&mut self, ctx: &egui::Context) {
        let exts: Vec<&str> = patina_slide::supported_extensions().to_vec();
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Slides", &exts)
            .add_filter("All files", &["*"])
            .pick_file()
        {
            self.open_path(path, ctx);
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Patina");
                ui.separator();
                #[cfg(not(target_arch = "wasm32"))]
                if ui.button("Open slide…").clicked() {
                    let ctx = ui.ctx().clone();
                    self.pick_file(&ctx);
                }
                if ui.button("Demo slide").clicked() {
                    let ctx = ui.ctx().clone();
                    self.open_source(Arc::new(SyntheticSource::demo()), &ctx);
                }
                if let Some(s) = &mut self.slide {
                    if ui
                        .button("Fit")
                        .on_hover_text("Show the whole slide (0)")
                        .clicked()
                    {
                        s.viewport = None;
                    }
                    ui.separator();
                    ui.label(&s.info().name);
                }
                if let Some(msg) = &self.status {
                    ui.separator();
                    ui.colored_label(Color32::from_rgb(220, 80, 80), msg);
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let Some(s) = &self.slide else { return };
        let ppp = f64::from(ui.ctx().pixels_per_point());
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                let info = s.info();
                ui.label(format!("{} × {} px", info.width(), info.height()));
                if let Some(v) = &s.viewport {
                    let level = v.level(info, ppp);
                    ui.separator();
                    ui.label(format!(
                        "level {level} of {} (downsample {:.1})",
                        info.levels.len(),
                        info.levels[level as usize].downsample
                    ));
                    ui.separator();
                    ui.label(format!("zoom {:.1}%", v.zoom * ppp * 100.0));
                }
                if let Some(mpp) = info.microns_per_pixel {
                    ui.separator();
                    ui.label(format!("{mpp:.3} µm/px"));
                }
                if let Some(vendor) = &info.vendor {
                    ui.separator();
                    ui.label(vendor);
                }
                if s.loader.busy() {
                    ui.separator();
                    ui.spinner();
                }
                if let Some(e) = &s.first_error {
                    ui.separator();
                    ui.colored_label(Color32::from_rgb(220, 80, 80), format!("tile error: {e}"));
                }
            });
        });
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let screen_e = response.rect;
        painter.rect_filled(screen_e, 0.0, Color32::from_gray(32));

        let Some(s) = &mut self.slide else {
            painter.text(
                screen_e.center(),
                egui::Align2::CENTER_CENTER,
                "Open a slide, drop one here, or try the demo slide.",
                egui::FontId::proportional(18.0),
                Color32::from_gray(180),
            );
            return;
        };
        s.frame += 1;
        s.receive(&ctx);

        let screen = to_rect(screen_e);
        let info = s.info().clone();
        let ppp = f64::from(ctx.pixels_per_point());
        let mut vp = *s.viewport.get_or_insert_with(|| {
            let mut v = Viewport::fit(&info, screen);
            if let Some(z) = self.options.zoom.take() {
                v.zoom *= z;
            }
            v
        });

        // Input: drag to pan, scroll or pinch to zoom at the pointer.
        if response.dragged() {
            let d = response.drag_delta();
            vp.pan_by_screen(Vec2::new(f64::from(d.x), f64::from(d.y)));
        }
        if response.hovered() {
            let (scroll, pinch, pointer) = ctx.input(|i| {
                (
                    i.smooth_scroll_delta().y,
                    i.zoom_delta(),
                    i.pointer.hover_pos(),
                )
            });
            let factor = (f64::from(scroll) * 0.002).exp() * f64::from(pinch);
            if (factor - 1.0).abs() > 1e-6 {
                let anchor = pointer.map_or(screen.center(), to_vec);
                vp.zoom_at(anchor, factor, &info, screen);
            }
        }
        if response.double_clicked() {
            let anchor = response
                .interact_pointer_pos()
                .map_or(screen.center(), to_vec);
            vp.zoom_at(anchor, 2.0, &info, screen);
        }
        let (zoom_in, zoom_out, fit) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals),
                i.key_pressed(egui::Key::Minus),
                i.key_pressed(egui::Key::Num0),
            )
        });
        if zoom_in {
            vp.zoom_at(screen.center(), 1.5, &info, screen);
        }
        if zoom_out {
            vp.zoom_at(screen.center(), 1.0 / 1.5, &info, screen);
        }
        if fit {
            vp = Viewport::fit(&info, screen);
        }
        vp.clamp_to_slide(&info);
        s.viewport = Some(vp);

        // Draw from the coarsest level down to the target level, so coarse
        // tiles show underneath while sharper ones load.
        let target = vp.level(&info, ppp);
        let coarsest = info.coarsest_level();
        let uv = ERect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        let mut missing_target = Vec::new();
        let mut missing_coarse = Vec::new();
        let painter = painter.with_clip_rect(screen_e);
        for level in (target..=coarsest).rev() {
            for t in vp.visible_tiles(&info, level, screen) {
                if let Some(c) = s.tiles.get_mut(&t.key) {
                    c.last_used = s.frame;
                    painter.image(c.texture.id(), to_erect(t.screen_rect), uv, Color32::WHITE);
                } else if !s.failed.contains(&t.key) {
                    if level == target {
                        missing_target.push(t.key);
                    } else if level == coarsest {
                        missing_coarse.push(t.key);
                    }
                }
            }
        }
        // The coarsest level is tiny and is the fallback for everything else,
        // so load it first.
        missing_coarse.extend(missing_target);
        let all_loaded = missing_coarse.is_empty();
        s.loader.set_wanted(missing_coarse);
        s.evict();

        draw_scale_bar(&painter, screen_e, &info, &vp);

        self.handle_screenshot(&ctx, all_loaded);
    }

    /// For `--screenshot`: once nothing is loading for a few frames, capture
    /// the window and quit.
    fn handle_screenshot(&mut self, ctx: &egui::Context, all_loaded: bool) {
        let Some(path) = self.options.screenshot.clone() else {
            return;
        };
        let busy = self.slide.as_ref().is_some_and(|s| s.loader.busy());
        if all_loaded && !busy {
            self.idle_frames += 1;
        } else {
            self.idle_frames = 0;
        }
        ctx.request_repaint();
        if self.idle_frames >= 3 && !self.screenshot_requested {
            self.screenshot_requested = true;
            let ctx2 = ctx.clone();
            ctx.request_screenshot(move |image| {
                save_screenshot(&path, &image);
                ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx2.request_repaint();
            });
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if let Some(path) = dropped
            .iter()
            .map(|f| f.path().to_path_buf())
            .find(|p| !p.as_os_str().is_empty())
        {
            self.open_path(path, ctx);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn save_screenshot(path: &std::path::Path, image: &egui::ColorImage) {
    let [w, h] = image.size;
    let bytes: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
    match image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
        Some(img) => match img.save(path) {
            Ok(()) => log::info!("saved screenshot to {}", path.display()),
            Err(e) => log::error!("could not save screenshot: {e}"),
        },
        None => log::error!("screenshot buffer has the wrong size"),
    }
}

#[cfg(target_arch = "wasm32")]
fn save_screenshot(_path: &std::path::Path, _image: &egui::ColorImage) {}

/// A scale bar in the bottom-left corner, when the slide's pixel size is known.
fn draw_scale_bar(painter: &egui::Painter, screen: ERect, info: &SlideInfo, vp: &Viewport) {
    let Some(mpp) = info.microns_per_pixel else {
        return;
    };
    // Microns per screen point, then pick a round length near 120 points.
    let um_per_pt = mpp / vp.zoom;
    let target = 120.0 * um_per_pt;
    let base = 10f64.powf(target.log10().floor());
    let mut len = base;
    for step in [2.0, 5.0] {
        if base * step <= target {
            len = base * step;
        }
    }
    let px = (len / um_per_pt) as f32;
    let label = if len >= 1000.0 {
        format!("{} mm", len / 1000.0)
    } else {
        format!("{len} µm")
    };
    let origin = screen.left_bottom() + EVec2::new(16.0, -16.0);
    let bg = ERect::from_min_max(
        origin + EVec2::new(-8.0, -28.0),
        origin + EVec2::new(px + 8.0, 8.0),
    );
    painter.rect_filled(bg, 4.0, Color32::from_black_alpha(140));
    painter.line_segment(
        [origin, origin + EVec2::new(px, 0.0)],
        egui::Stroke::new(3.0, Color32::WHITE),
    );
    painter.text(
        origin + EVec2::new(px / 2.0, -6.0),
        egui::Align2::CENTER_BOTTOM,
        label,
        egui::FontId::proportional(13.0),
        Color32::WHITE,
    );
}

fn to_vec(p: Pos2) -> Vec2 {
    Vec2::new(f64::from(p.x), f64::from(p.y))
}

fn to_rect(r: ERect) -> Rect {
    Rect::from_min_max(to_vec(r.min), to_vec(r.max))
}

fn to_erect(r: Rect) -> ERect {
    ERect::from_min_max(
        Pos2::new(r.min.x as f32, r.min.y as f32),
        Pos2::new(r.max.x as f32, r.max.y as f32),
    )
}

impl eframe::App for ViewerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_drops(&ctx);
        self.top_bar(ui);
        self.status_bar(ui);
        egui::CentralPanel::no_frame().show(ui, |ui| self.canvas(ui));
    }
}
