//! The channel lens: a round magnifier that shows other channels of the
//! same image under the pointer, with the rest of the view unchanged.
//!
//! The design follows Scope2Screen's channel lens (see
//! `docs/reference/viewer-research/lens.md`): a plain magnifier (no
//! fisheye, which distorts cell shapes), with its own channel set, so a
//! reader can keep DAPI and one marker on screen and check a second marker
//! inside the lens. It has its own tile loader and GPU tiles, blended on
//! the GPU with the view's colours and ranges for the lens's channels, and
//! clips them to a circle in the tile shader's vertex list.

use std::sync::Arc;

use egui::{Color32, Pos2, Stroke};
use patina_api::{Value, json};
use patina_core::{
    ChannelDisplay, Detections, PathClass, Rect, SlideInfo, TileSource, Vec2, Viewport,
};

use crate::loader::TileLoader;
use crate::render::TileRenderer;

/// Tiles kept on the GPU for the lens.
const MAX_LENS_TEXTURES: usize = 256;

pub struct Lens {
    /// Times the view's zoom.
    pub magnification: f64,
    /// Radius on screen, in points.
    pub radius: f32,
    /// Channels shown in the lens; `None` for the view's own.
    pub channels: Option<Vec<usize>>,
    /// Pinned at a slide point; `None` follows the pointer.
    pub pinned: Option<Vec2>,
    /// Draw detection outlines inside the lens.
    pub outlines: bool,
    /// Where the lens was last drawn: slide point at its centre, and its
    /// radius in slide pixels.
    pub center: Option<Vec2>,
    pub radius_slide: f64,
    renderer: Option<TileRenderer>,
    loader: Option<(usize, TileLoader)>,
    displays: Vec<ChannelDisplay>,
    generation: u64,
}

impl Lens {
    pub fn new(renderer: Option<TileRenderer>) -> Self {
        Self {
            magnification: 2.0,
            radius: 140.0,
            channels: None,
            pinned: None,
            outlines: true,
            center: None,
            radius_slide: 0.0,
            renderer,
            loader: None,
            displays: Vec::new(),
            generation: 0,
        }
    }

    /// Forget the slide's tiles (a new slide opened).
    pub fn reset(&mut self) {
        self.loader = None;
        if let Some(r) = &mut self.renderer {
            r.clear();
        }
        self.center = None;
        self.pinned = None;
        self.channels = None;
    }

    /// The lens's channel displays: the view's colours and ranges, with
    /// only the lens's channels visible.
    pub fn displays_for(&self, view: &[ChannelDisplay]) -> Vec<ChannelDisplay> {
        match &self.channels {
            None => view.to_vec(),
            Some(set) => view
                .iter()
                .enumerate()
                .map(|(i, d)| ChannelDisplay {
                    visible: set.contains(&i),
                    ..*d
                })
                .collect(),
        }
    }

    /// Settings as JSON, for `lens.state`.
    pub fn json(&self, on: bool, names: &[String]) -> Value {
        let channels: Option<Vec<&String>> = self
            .channels
            .as_ref()
            .map(|c| c.iter().filter_map(|&i| names.get(i)).collect());
        json!({
            "on": on,
            "magnification": self.magnification,
            "radius": self.radius,
            "channels": channels,
            "pinned": self.pinned.map(|p| [p.x, p.y]),
            "outlines": self.outlines,
            "center": self.center.map(|p| [p.x, p.y]),
            "radius_slide_px": self.radius_slide,
        })
    }

    /// Apply `lens.set` arguments (except `on`).
    pub fn set(&mut self, args: &Value, names: &[String]) -> Result<(), String> {
        if let Some(m) = args["magnification"].as_f64() {
            if !(0.5..=32.0).contains(&m) {
                return Err("magnification is 0.5 to 32".into());
            }
            self.magnification = m;
        }
        if let Some(r) = args["radius"].as_f64() {
            self.radius = (r as f32).clamp(40.0, 400.0);
        }
        if let Some(o) = args["outlines"].as_bool() {
            self.outlines = o;
        }
        match args.get("center") {
            Some(Value::Array(a)) if a.len() == 2 => {
                let x = a[0].as_f64().ok_or("center is [x, y]")?;
                let y = a[1].as_f64().ok_or("center is [x, y]")?;
                self.pinned = Some(Vec2::new(x, y));
            }
            Some(Value::Null) => self.pinned = None,
            Some(_) => return Err("center is [x, y] or null".into()),
            None => {}
        }
        if let Some(list) = args.get("channels") {
            let Some(a) = list.as_array() else {
                return Err("channels is a list of names or indices".into());
            };
            if a.is_empty() {
                self.channels = None;
            } else {
                let mut out = Vec::new();
                for c in a {
                    let i = match c {
                        Value::Number(n) => n.as_u64().map(|n| n as usize),
                        Value::String(s) => names.iter().position(|n| n == s),
                        _ => None,
                    }
                    .filter(|&i| i < names.len())
                    .ok_or_else(|| format!("no channel {c}; channels: {names:?}"))?;
                    if !out.contains(&i) {
                        out.push(i);
                    }
                }
                self.channels = Some(out);
            }
        }
        self.generation += 1;
        Ok(())
    }

    /// Draw the lens over the view. `pointer` is the hover position, if
    /// any. Returns true while lens tiles are still loading.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        painter: &egui::Painter,
        source: &Arc<dyn TileSource>,
        info: &SlideInfo,
        view_displays: &[ChannelDisplay],
        adjust: patina_core::DisplayAdjust,
        vp: &Viewport,
        screen: Rect,
        canvas: egui::Rect,
        pointer: Option<Pos2>,
        ppp: f64,
        frame: u64,
        ctx: &egui::Context,
        dets: Option<(&Detections, &[PathClass])>,
        names: &[String],
    ) -> bool {
        let Some(mut renderer) = self.renderer.take() else {
            return false;
        };
        let busy = self.paint_with(
            &mut renderer,
            painter,
            source,
            info,
            view_displays,
            adjust,
            vp,
            screen,
            canvas,
            pointer,
            ppp,
            frame,
            ctx,
            dets,
            names,
        );
        self.renderer = Some(renderer);
        busy
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_with(
        &mut self,
        renderer: &mut TileRenderer,
        painter: &egui::Painter,
        source: &Arc<dyn TileSource>,
        info: &SlideInfo,
        view_displays: &[ChannelDisplay],
        adjust: patina_core::DisplayAdjust,
        vp: &Viewport,
        screen: Rect,
        canvas: egui::Rect,
        pointer: Option<Pos2>,
        ppp: f64,
        frame: u64,
        ctx: &egui::Context,
        dets: Option<(&Detections, &[PathClass])>,
        names: &[String],
    ) -> bool {
        let centre = match self.pinned {
            Some(p) => {
                let s = vp.slide_to_screen(p, screen);
                Pos2::new(s.x as f32, s.y as f32)
            }
            None => match pointer.filter(|p| canvas.contains(*p)) {
                Some(p) => p,
                None => return false,
            },
        };
        let slide_c =
            vp.screen_to_slide(Vec2::new(f64::from(centre.x), f64::from(centre.y)), screen);
        let zoom = (vp.zoom * self.magnification).min(patina_core::viewport::MAX_ZOOM * 4.0);
        let lvp = Viewport {
            center: slide_c,
            zoom,
        };
        let r = f64::from(self.radius);
        let lscreen = Rect::from_min_size(
            Vec2::new(f64::from(centre.x) - r, f64::from(centre.y) - r),
            2.0 * r,
            2.0 * r,
        );
        self.center = Some(slide_c);
        self.radius_slide = r / zoom;

        // The lens's own loader, blending with the lens displays.
        let key = Arc::as_ptr(source).cast::<()>() as usize;
        let displays = self.displays_for(view_displays);
        if self.loader.as_ref().is_none_or(|(k, _)| *k != key) {
            renderer.clear();
            self.generation += 1;
            self.displays = displays.clone();
            self.loader = Some((
                key,
                TileLoader::new(source.clone(), displays.clone(), ctx.clone()),
            ));
            if let Some((_, l)) = &self.loader {
                l.set_displays(self.generation, displays.clone());
            }
        } else if displays != self.displays {
            self.generation += 1;
            self.displays = displays.clone();
            if let Some((_, l)) = &self.loader {
                l.set_displays(self.generation, displays.clone());
            }
        }
        let (_, loader) = self.loader.as_ref().expect("loader made above");
        renderer.set_displays(self.generation, &self.displays);
        for (k, generation, result) in loader.drain() {
            if let Ok(d) = result {
                renderer.upload(k, &d, frame, generation);
            }
        }
        let target = lvp.level(info, ppp);
        let coarsest = info.coarsest_level();
        let mut quads = Vec::new();
        let mut wanted = Vec::new();
        for level in (target..=coarsest).rev() {
            for t in lvp.visible_tiles(info, level, lscreen) {
                if renderer.touch(&t.key, frame) {
                    quads.push((t.key, to_erect(t.screen_rect)));
                    if renderer.is_current(&t.key, self.generation) {
                        continue;
                    }
                }
                if level == target || level == coarsest {
                    wanted.push(t.key);
                }
            }
        }
        wanted.sort_by_key(|k| std::cmp::Reverse(k.level));
        loader.set_wanted(wanted);
        renderer.evict(MAX_LENS_TEXTURES, |k| k.level == coarsest);

        // A dark backing so the lens reads as a lens while tiles load.
        painter.circle_filled(centre, self.radius, Color32::from_gray(10));
        painter.add(renderer.paint_callback_clipped(
            canvas,
            &quads,
            adjust,
            Some((centre, self.radius)),
        ));

        if self.outlines
            && let Some((d, classes)) = dets
        {
            paint_outlines(painter, d, classes, &lvp, lscreen, centre, self.radius);
        }
        // Rim and label.
        painter.circle_stroke(
            centre,
            self.radius,
            Stroke::new(3.0, Color32::from_gray(20)),
        );
        painter.circle_stroke(
            centre,
            self.radius - 1.5,
            Stroke::new(1.5, Color32::from_gray(230)),
        );
        let shown: Vec<&str> = displays
            .iter()
            .enumerate()
            .filter(|(_, d)| d.visible)
            .filter_map(|(i, _)| names.get(i).map(String::as_str))
            .collect();
        let label = if shown.is_empty() || names.is_empty() {
            format!("{}×", self.magnification)
        } else {
            format!("{}×  {}", self.magnification, shown.join(", "))
        };
        let at = centre + egui::vec2(0.0, self.radius + 4.0);
        let font = egui::FontId::proportional(12.0);
        let galley = painter.layout_no_wrap(label, font, Color32::WHITE);
        let rect = egui::Rect::from_center_size(
            at + egui::vec2(0.0, galley.size().y / 2.0 + 2.0),
            galley.size() + egui::vec2(10.0, 4.0),
        );
        painter.rect_filled(rect, 4.0, Color32::from_black_alpha(180));
        painter.galley(rect.min + egui::vec2(5.0, 2.0), galley, Color32::WHITE);
        loader.busy()
    }
}

fn to_erect(r: Rect) -> egui::Rect {
    egui::Rect::from_min_max(
        Pos2::new(r.min.x as f32, r.min.y as f32),
        Pos2::new(r.max.x as f32, r.max.y as f32),
    )
}

/// Cell outlines whose centroid is inside the lens, in their class colour.
fn paint_outlines(
    painter: &egui::Painter,
    dets: &Detections,
    classes: &[PathClass],
    lvp: &Viewport,
    lscreen: Rect,
    centre: Pos2,
    radius: f32,
) {
    let vis = lvp.visible_slide_rect(lscreen);
    let idx = dets.in_rect([
        vis.min.x as f32,
        vis.min.y as f32,
        vis.max.x as f32,
        vis.max.y as f32,
    ]);
    if idx.len() > 5000 {
        return;
    }
    let to = |p: [f32; 2]| {
        let s = lvp.slide_to_screen(Vec2::new(f64::from(p[0]), f64::from(p[1])), lscreen);
        Pos2::new(s.x as f32, s.y as f32)
    };
    let palette = crate::analysis::ClassColors::of(dets, classes);
    for i in idx {
        let d = &dets.items()[i];
        if !d
            .outline()
            .iter()
            .all(|p| to(*p).distance(centre) < radius - 1.0)
        {
            continue;
        }
        let c = palette.color(d.class.as_deref());
        let col = Color32::from_rgb(c[0], c[1], c[2]);
        let line: Vec<Pos2> = d.outline().iter().map(|p| to(*p)).collect();
        painter.add(egui::Shape::closed_line(line, Stroke::new(1.2, col)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lens_settings() {
        let names: Vec<String> = ["DAPI", "CD3", "CD8"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut l = Lens::new(None);
        l.set(&json!({"magnification": 4, "channels": ["CD8", 0], "center": [10, 20], "radius": 1000}), &names)
            .unwrap();
        assert_eq!(l.magnification, 4.0);
        assert_eq!(l.channels, Some(vec![2, 0]));
        assert_eq!(l.radius, 400.0);
        assert_eq!(l.pinned, Some(Vec2::new(10.0, 20.0)));
        let j = l.json(true, &names);
        assert_eq!(j["channels"], json!(["CD8", "DAPI"]));
        assert!(l.set(&json!({"channels": ["CD99"]}), &names).is_err());
        assert!(l.set(&json!({"magnification": 100}), &names).is_err());
        l.set(&json!({"channels": [], "center": null}), &names)
            .unwrap();
        assert_eq!(l.channels, None);
        assert_eq!(l.pinned, None);

        let view = vec![
            ChannelDisplay {
                color: [0, 0, 255],
                min: 0.0,
                max: 1.0,
                gamma: 1.0,
                visible: true,
            },
            ChannelDisplay {
                color: [0, 255, 0],
                min: 0.0,
                max: 1.0,
                gamma: 1.0,
                visible: true,
            },
            ChannelDisplay {
                color: [255, 0, 0],
                min: 0.0,
                max: 1.0,
                gamma: 1.0,
                visible: false,
            },
        ];
        l.channels = Some(vec![2]);
        let d = l.displays_for(&view);
        assert_eq!(
            d.iter().map(|d| d.visible).collect::<Vec<_>>(),
            [false, false, true]
        );
        assert_eq!(d[2].color, [255, 0, 0]);
    }
}
