//! Rendering a figure: read each panel's pixels, shade them with the
//! panel's display settings, and list the overlays.

use serde::Serialize;
use tiny_skia::Pixmap;

use crate::color::{self, Deficiency};
use crate::draw::{self, Shape};
use crate::layout::{self, Layout, pt_to_mm};
use crate::{Corner, Display, Figure, Mark, Panel, SlideRef, format_length, nice_length};

/// Raw pixel values of a region: channels interleaved, row-major. R, G, B
/// (0 to 255) for brightfield; one value per channel otherwise, in the
/// slide's own units.
#[derive(Debug, Clone, PartialEq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub channels: usize,
    pub data: Vec<f32>,
}

/// Reads slide regions for [`render`]. The app reads slide files, server
/// slides and demo slides; tests read made-up pixels.
pub trait PixelReader {
    /// `width` x `height` pixels covering level-0 `region` (x, y, width,
    /// height) of `slide`.
    fn read(
        &self,
        slide: &SlideRef,
        region: [f64; 4],
        width: u32,
        height: u32,
    ) -> Result<Pixels, String>;
}

/// Rendering options.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// Resolution instead of the figure's own, for previews.
    pub dpi: Option<f64>,
    /// Show the figure as a reader with this deficiency sees it.
    pub simulate: Option<Deficiency>,
}

/// What became of one panel.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PanelInfo {
    pub id: String,
    pub letter: String,
    /// x, y, width, height on the page, pixels.
    pub rect: [u32; 4],
    /// Level-0 pixels per output pixel. Below 1 the panel is enlarged
    /// beyond the scan's resolution.
    pub downsample: f64,
    /// µm per output pixel, when the slide's pixel size is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub um_per_pixel: Option<f64>,
    /// The scale bar drawn, µm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale_bar_um: Option<f64>,
    /// Why the pixels could not be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A rendered figure: panel rasters plus overlays.
#[derive(Debug, Clone)]
pub struct Rendered {
    pub width: u32,
    pub height: u32,
    pub dpi: f64,
    pub layout: Layout,
    /// RGBA8 of each panel, its size as in `info[i].rect`.
    pub rasters: Vec<Vec<u8>>,
    pub info: Vec<PanelInfo>,
    pub shapes: Vec<Shape>,
    pub simulate: Option<Deficiency>,
}

impl Rendered {
    /// The whole figure as one raster.
    pub fn pixmap(&self) -> Pixmap {
        let mut pm = Pixmap::new(self.width.max(1), self.height.max(1)).expect("non-zero size");
        pm.fill(tiny_skia::Color::WHITE);
        let w = self.width as usize;
        {
            let data = pm.data_mut();
            for (info, raster) in self.info.iter().zip(&self.rasters) {
                let [x, y, pw, ph] = info.rect;
                for row in 0..ph as usize {
                    let dy = y as usize + row;
                    if dy >= self.height as usize {
                        break;
                    }
                    let n = (pw as usize).min(w.saturating_sub(x as usize));
                    let d = (dy * w + x as usize) * 4;
                    let s = row * pw as usize * 4;
                    data[d..d + n * 4].copy_from_slice(&raster[s..s + n * 4]);
                }
            }
        }
        draw::draw(&mut pm, &self.shapes);
        if let Some(d) = self.simulate {
            color::simulate(pm.data_mut(), d);
        }
        pm
    }

    /// RGB8 of the whole figure, row-major.
    pub fn rgb(&self) -> Vec<u8> {
        let pm = self.pixmap();
        pm.data()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect()
    }
}

/// Shade raw pixels into RGBA8 with `display`.
pub fn shade(px: &Pixels, display: &Display) -> Vec<u8> {
    let n = (px.width * px.height) as usize;
    let mut out = Vec::with_capacity(n * 4);
    match display {
        Display::Rgb { adjust } => {
            let lut = adjust.lut();
            for i in 0..n {
                for k in 0..3 {
                    let v = px
                        .data
                        .get(i * px.channels + k.min(px.channels - 1))
                        .copied()
                        .unwrap_or(255.0);
                    out.push(lut[v.clamp(0.0, 255.0).round() as usize]);
                }
                out.push(255);
            }
        }
        Display::Channels { channels, .. } => {
            let cols: Vec<[f32; 3]> = channels
                .iter()
                .map(|d| d.color.map(|c| f32::from(c) / 255.0))
                .collect();
            for i in 0..n {
                let mut acc = [0f32; 3];
                for (c, d) in channels.iter().enumerate().take(px.channels) {
                    if !d.visible {
                        continue;
                    }
                    let l = d.level(px.data[i * px.channels + c]);
                    for k in 0..3 {
                        acc[k] += l * cols[c][k];
                    }
                }
                out.extend(
                    acc.iter()
                        .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8),
                );
                out.push(255);
            }
        }
    }
    out
}

/// Mean luminance of `raster` (size `w` x `h`) inside a box.
fn mean_luminance(raster: &[u8], w: u32, h: u32, b: [f32; 4]) -> f32 {
    let x0 = (b[0].max(0.0) as u32).min(w);
    let y0 = (b[1].max(0.0) as u32).min(h);
    let x1 = ((b[0] + b[2]).ceil().max(0.0) as u32).min(w);
    let y1 = ((b[1] + b[3]).ceil().max(0.0) as u32).min(h);
    let mut sum = 0.0;
    let mut n = 0u32;
    let step = (((x1 - x0) * (y1 - y0)) / 4096).max(1);
    let mut k = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            k += 1;
            if k % step != 0 {
                continue;
            }
            let i = ((y * w + x) * 4) as usize;
            sum += color::luminance([raster[i], raster[i + 1], raster[i + 2]]);
            n += 1;
        }
    }
    if n == 0 { 1.0 } else { sum / n as f32 }
}

/// Text and bar colour, and the box behind them, for a background of this
/// luminance.
fn contrast(lum: f32) -> ([u8; 3], [u8; 4]) {
    // Stained brightfield tissue (pink, purple) sits around 0.2 to 0.4 in
    // linear luminance; fluorescence backgrounds near 0. Black on a white
    // box for anything but dark backgrounds keeps every brightfield panel
    // of a figure the same.
    if lum > 0.12 {
        ([0, 0, 0], [255, 255, 255, 200])
    } else {
        ([255, 255, 255], [0, 0, 0, 170])
    }
}

/// The scale bar length for a panel, µm, or `None` with no pixel size.
pub fn scale_bar_um(p: &Panel) -> Option<f64> {
    let mpp = p.slide.microns_per_pixel.filter(|m| *m > 0.0)?;
    let len = p
        .scale_bar
        .length_um
        .filter(|l| *l > 0.0)
        .unwrap_or_else(|| nice_length(p.region[2] * mpp * 0.2));
    (len > 0.0).then_some(len)
}

/// Render `fig`.
pub fn render(fig: &Figure, reader: &dyn PixelReader, opts: Options) -> Rendered {
    let dpi = opts.dpi.unwrap_or(fig.dpi).clamp(10.0, 2400.0);
    let lay = layout::layout(fig);
    let (width, height) = lay.size_px(dpi);
    let mm = |v: f64| layout::px(v, dpi) as f32;
    let font = mm(pt_to_mm(fig.font_pt));
    let letter = mm(pt_to_mm(fig.letter_pt));
    let margin = mm(1.0).max(1.0);
    let pad = (font * 0.25).max(1.0);
    let line = mm(0.3).max(1.0);

    let mut rasters = Vec::with_capacity(fig.panels.len());
    let mut info = Vec::with_capacity(fig.panels.len());
    for (i, (p, placed)) in fig.panels.iter().zip(&lay.panels).enumerate() {
        let rect = placed.pixels(dpi);
        let (pw, ph) = (rect[2], rect[3]);
        let downsample = p.region[2] / f64::from(pw);
        let (raster, error) = match reader.read(&p.slide, p.region, pw, ph) {
            Ok(px) if px.width == pw && px.height == ph && px.channels > 0 => {
                (shade(&px, &p.display), None)
            }
            Ok(px) => (
                vec![200; (pw * ph * 4) as usize],
                Some(format!(
                    "read {}x{} pixels, wanted {pw}x{ph}",
                    px.width, px.height
                )),
            ),
            Err(e) => (vec![200; (pw * ph * 4) as usize], Some(e)),
        };
        info.push(PanelInfo {
            id: p.id.clone(),
            letter: fig.letter(i),
            rect,
            downsample,
            um_per_pixel: p.slide.microns_per_pixel.map(|m| m * downsample),
            scale_bar_um: None,
            error,
        });
        rasters.push(raster);
    }

    let mut shapes = Vec::new();
    for (i, p) in fig.panels.iter().enumerate() {
        let [x, y, pw, ph] = info[i].rect;
        let (x, y, pw, ph) = (x as f32, y as f32, pw as f32, ph as f32);
        let raster = &rasters[i];
        let lum = |b: [f32; 4]| {
            mean_luminance(
                raster,
                pw as u32,
                ph as u32,
                [b[0] - x, b[1] - y, b[2], b[3]],
            )
        };
        // Level-0 slide position to page pixels.
        let sx = pw as f64 / p.region[2];
        let sy = ph as f64 / p.region[3];
        let to_page = |pt: [f64; 2]| -> [f32; 2] {
            [
                x + ((pt[0] - p.region[0]) * sx) as f32,
                y + ((pt[1] - p.region[1]) * sy) as f32,
            ]
        };

        if info[i].error.is_some() {
            let m = crate::text::measure("Slide not available", font);
            shapes.push(Shape::Text {
                x: x + (pw - m.width) / 2.0,
                y: y + ph / 2.0,
                text: "Slide not available".into(),
                em_px: font,
                color: [90, 90, 90],
                bold: false,
            });
        }

        // Boxes on this panel for its insets.
        for j in fig.insets_of(i) {
            let q = &fig.panels[j];
            if q.slide.uri != p.slide.uri {
                continue;
            }
            let a = to_page([q.region[0], q.region[1]]);
            let b = to_page([q.region[0] + q.region[2], q.region[1] + q.region[3]]);
            let (x0, y0) = (a[0].max(x), a[1].max(y));
            let (x1, y1) = (b[0].min(x + pw), b[1].min(y + ph));
            if x1 - x0 < 1.0 || y1 - y0 < 1.0 {
                continue;
            }
            shapes.push(Shape::Rect {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
                fill: None,
                stroke: Some((q.frame_color(), line)),
            });
        }
        // An inset's own frame, in the same colour as its box.
        if p.inset_of.is_some() {
            shapes.push(Shape::Rect {
                x,
                y,
                w: pw,
                h: ph,
                fill: None,
                stroke: Some((p.frame_color(), line)),
            });
        }

        for m in &p.marks {
            match m {
                Mark::Arrow { from, to, color } => {
                    shapes.extend(draw::arrow(
                        to_page(*from),
                        to_page(*to),
                        *color,
                        line * 1.5,
                    ));
                }
                Mark::Box { rect, color } => {
                    let a = to_page([rect[0], rect[1]]);
                    let b = to_page([rect[0] + rect[2], rect[1] + rect[3]]);
                    shapes.push(Shape::Rect {
                        x: a[0],
                        y: a[1],
                        w: b[0] - a[0],
                        h: b[1] - a[1],
                        fill: None,
                        stroke: Some((*color, line)),
                    });
                }
                Mark::Text { at, text, color } => {
                    let a = to_page(*at);
                    let m = crate::text::measure(text, font);
                    shapes.push(Shape::Text {
                        x: a[0],
                        y: a[1] + m.ascent,
                        text: text.clone(),
                        em_px: font,
                        color: *color,
                        bold: false,
                    });
                }
            }
        }

        // Scale bar with its length above it, on a box that contrasts with
        // the tissue under it.
        if p.scale_bar.show
            && let Some(len) = scale_bar_um(p)
            && let Some(mpp) = p.slide.microns_per_pixel
        {
            let bar = (len / mpp * sx) as f32;
            let thick = (font * 0.28).max(1.5);
            let label = format_length(len);
            let m = crate::text::measure(&label, font);
            let bw = bar.max(m.width) + 2.0 * pad;
            let bh = m.ascent + m.descent * 0.3 + pad * 0.8 + thick + 2.0 * pad;
            if bar >= 2.0 && bw < pw - 2.0 * margin && bh < ph - 2.0 * margin {
                let bx = match p.scale_bar.position {
                    Corner::BottomRight | Corner::TopRight => x + pw - margin - bw,
                    _ => x + margin,
                };
                let by = match p.scale_bar.position {
                    Corner::BottomRight | Corner::BottomLeft => y + ph - margin - bh,
                    _ => y + margin,
                };
                let (fg, bg) = contrast(lum([bx, by, bw, bh]));
                shapes.push(Shape::Rect {
                    x: bx,
                    y: by,
                    w: bw,
                    h: bh,
                    fill: Some(bg),
                    stroke: None,
                });
                let base = by + pad + m.ascent;
                shapes.push(Shape::Text {
                    x: bx + (bw - m.width) / 2.0,
                    y: base,
                    text: label,
                    em_px: font,
                    color: fg,
                    bold: false,
                });
                shapes.push(Shape::Rect {
                    x: bx + (bw - bar) / 2.0,
                    y: by + bh - pad - thick,
                    w: bar,
                    h: thick,
                    fill: Some([fg[0], fg[1], fg[2], 255]),
                    stroke: None,
                });
                info[i].scale_bar_um = Some(len);
            }
        }

        // Panel letter, top left.
        let l = fig.letter(i);
        if fig.letters != crate::Letters::None && !l.is_empty() {
            let m = crate::text::measure(&l, letter);
            let bw = m.width + letter * 0.06 + 2.0 * pad;
            let bh = m.ascent + 2.0 * pad;
            let (bx, by) = (x + margin * 0.5, y + margin * 0.5);
            let (fg, bg) = contrast(lum([bx, by, bw, bh]));
            shapes.push(Shape::Rect {
                x: bx,
                y: by,
                w: bw,
                h: bh,
                fill: Some(bg),
                stroke: None,
            });
            shapes.push(Shape::Text {
                x: bx + pad,
                y: by + pad + m.ascent * 0.95,
                text: l,
                em_px: letter,
                color: fg,
                bold: true,
            });
        }

        // Top right: the caption, then each visible channel in its colour.
        let mut lines: Vec<(String, Option<[u8; 3]>)> = Vec::new();
        if p.show_caption && !p.caption.trim().is_empty() {
            lines.push((p.caption.trim().to_owned(), None));
        }
        if p.channel_key {
            for (name, c) in p.display.visible() {
                lines.push((name, Some(c)));
            }
        }
        if !lines.is_empty() {
            let ms: Vec<_> = lines
                .iter()
                .map(|(t, _)| crate::text::measure(t, font))
                .collect();
            let lh = ms[0].ascent + ms[0].descent + pad * 0.4;
            let bw = ms.iter().map(|m| m.width).fold(0.0, f32::max) + 2.0 * pad;
            let bh = lh * lines.len() as f32 + 2.0 * pad - pad * 0.4;
            if bw < pw * 0.7 && bh < ph * 0.7 {
                let (bx, by) = (x + pw - margin * 0.5 - bw, y + margin * 0.5);
                let any_colour = lines.iter().any(|(_, c)| c.is_some());
                let (fg, bg) = if any_colour {
                    ([255, 255, 255], [0, 0, 0, 200])
                } else {
                    contrast(lum([bx, by, bw, bh]))
                };
                shapes.push(Shape::Rect {
                    x: bx,
                    y: by,
                    w: bw,
                    h: bh,
                    fill: Some(bg),
                    stroke: None,
                });
                for (k, ((t, c), m)) in lines.iter().zip(&ms).enumerate() {
                    // Dark hues (pure blue) are hard to read on black: lift
                    // them towards white for the text only.
                    let col = c.map_or(fg, |c| {
                        if color::luminance(c) < 0.15 {
                            c.map(|v| (f32::from(v) * 0.5 + 127.5) as u8)
                        } else {
                            c
                        }
                    });
                    shapes.push(Shape::Text {
                        x: bx + bw - pad - m.width,
                        y: by + pad + m.ascent + lh * k as f32,
                        text: t.clone(),
                        em_px: font,
                        color: col,
                        bold: false,
                    });
                }
            }
        }
    }

    Rendered {
        width,
        height,
        dpi,
        layout: lay,
        rasters,
        info,
        shapes,
        simulate: opts.simulate,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{Figure, Panel};
    use patina_core::{ChannelDisplay, DisplayAdjust};

    /// Brightfield: pink tissue (230, 180, 200) everywhere. Multichannel:
    /// channel c reads 1000 * (c + 1).
    pub struct Flat;

    impl PixelReader for Flat {
        fn read(
            &self,
            slide: &SlideRef,
            _: [f64; 4],
            width: u32,
            height: u32,
        ) -> Result<Pixels, String> {
            if slide.uri == "missing" {
                return Err("no such slide".into());
            }
            let n = (width * height) as usize;
            if slide.uri.starts_with("multi") {
                let mut data = Vec::with_capacity(n * 2);
                for _ in 0..n {
                    data.extend([1000.0, 2000.0]);
                }
                return Ok(Pixels {
                    width,
                    height,
                    channels: 2,
                    data,
                });
            }
            let mut data = Vec::with_capacity(n * 3);
            for _ in 0..n {
                data.extend([230.0, 180.0, 200.0]);
            }
            Ok(Pixels {
                width,
                height,
                channels: 3,
                data,
            })
        }
    }

    pub fn slide(uri: &str) -> SlideRef {
        SlideRef {
            uri: uri.into(),
            name: uri.into(),
            id: None,
            width: 10_000,
            height: 10_000,
            microns_per_pixel: Some(0.5),
        }
    }

    pub fn he(id: &str, region: [f64; 4]) -> Panel {
        Panel::new(
            id.into(),
            slide("he.svs"),
            region,
            Display::Rgb {
                adjust: DisplayAdjust::IDENTITY,
            },
        )
    }

    pub fn multi(id: &str) -> Panel {
        let d = |c: [u8; 3]| ChannelDisplay {
            color: c,
            min: 0.0,
            max: 2000.0,
            gamma: 1.0,
            visible: true,
        };
        Panel::new(
            id.into(),
            slide("multi.ome.tif"),
            [0.0, 0.0, 1000.0, 1000.0],
            Display::Channels {
                names: vec!["DAPI".into(), "CD8".into()],
                channels: vec![d([0, 0, 255]), d([255, 0, 255])],
            },
        )
    }

    #[test]
    fn panels_are_shaded_and_placed() {
        let mut f = Figure::new("F");
        f.width_mm = 50.8; // 2 inches
        f.dpi = 100.0;
        f.columns = 1;
        f.gutter_mm = 0.0;
        f.letters = crate::Letters::None;
        let mut p = he("p1", [0.0, 0.0, 2000.0, 1000.0]);
        p.scale_bar.show = false;
        f.panels.push(p);
        let r = render(&f, &Flat, Options::default());
        assert_eq!((r.width, r.height), (200, 100));
        assert_eq!(r.info[0].rect, [0, 0, 200, 100]);
        assert!((r.info[0].downsample - 10.0).abs() < 1e-9);
        let pm = r.pixmap();
        let c = pm.pixel(100, 50).unwrap().demultiply();
        assert_eq!((c.red(), c.green(), c.blue()), (230, 180, 200));
    }

    #[test]
    fn channels_blend_additively() {
        let p = multi("p1");
        let px = Pixels {
            width: 1,
            height: 1,
            channels: 2,
            data: vec![1000.0, 2000.0],
        };
        // DAPI at half in blue, CD8 at full in magenta.
        assert_eq!(shade(&px, &p.display), vec![255, 0, 255, 255]);
    }

    #[test]
    fn scale_bars_have_the_right_length() {
        let mut f = Figure::new("F");
        f.width_mm = 50.8;
        f.dpi = 100.0;
        f.columns = 1;
        f.gutter_mm = 0.0;
        // 2000 level-0 px at 0.5 µm = 1000 µm across 200 px: 5 µm per px.
        f.panels.push(he("p1", [0.0, 0.0, 2000.0, 2000.0]));
        let r = render(&f, &Flat, Options::default());
        assert_eq!(r.info[0].scale_bar_um, Some(200.0), "a fifth of 1000 µm");
        let bar = r
            .shapes
            .iter()
            .find_map(|s| match s {
                Shape::Rect {
                    w,
                    h,
                    fill: Some(c),
                    ..
                } if *h < 10.0 && c[3] == 255 => Some(*w),
                _ => None,
            })
            .expect("a bar");
        assert!(
            (bar - 40.0).abs() < 0.01,
            "200 µm at 5 µm per px is 40 px, got {bar}"
        );
        let label = r
            .shapes
            .iter()
            .any(|s| matches!(s, Shape::Text { text, .. } if text == "200 µm"));
        assert!(label);
        // Light tissue: black bar on a white box.
        assert!(r.shapes.iter().any(|s| matches!(
            s,
            Shape::Rect {
                fill: Some([0, 0, 0, 255]),
                ..
            }
        )));
    }

    #[test]
    fn no_pixel_size_means_no_scale_bar() {
        let mut f = Figure::new("F");
        let mut p = he("p1", [0.0, 0.0, 100.0, 100.0]);
        p.slide.microns_per_pixel = None;
        f.panels.push(p);
        let r = render(
            &f,
            &Flat,
            Options {
                dpi: Some(72.0),
                ..Default::default()
            },
        );
        assert_eq!(r.info[0].scale_bar_um, None);
    }

    #[test]
    fn insets_get_a_box_on_their_parent_and_a_frame() {
        let mut f = Figure::new("F");
        f.dpi = 72.0;
        f.panels.push(he("p1", [0.0, 0.0, 4000.0, 4000.0]));
        let mut inset = he("p2", [1000.0, 1000.0, 1000.0, 1000.0]);
        inset.inset_of = Some("p1".into());
        inset.color = Some([255, 200, 0]);
        f.panels.push(inset);
        let r = render(&f, &Flat, Options::default());
        let frames: Vec<_> = r
            .shapes
            .iter()
            .filter_map(|s| match s {
                Shape::Rect {
                    x,
                    y,
                    w,
                    h,
                    stroke: Some((c, _)),
                    ..
                } if *c == [255, 200, 0] => Some([*x, *y, *w, *h]),
                _ => None,
            })
            .collect();
        assert_eq!(frames.len(), 2, "box on the parent and frame on the inset");
        let [px, py, pw, _] = r.info[0].rect.map(|v| v as f32);
        let b = frames[0];
        assert!((b[0] - (px + pw / 4.0)).abs() < 1.0 && (b[1] - (py + pw / 4.0)).abs() < 1.0);
        assert!((b[2] - pw / 4.0).abs() < 1.0);
    }

    #[test]
    fn multichannel_panels_get_a_colour_key() {
        let mut f = Figure::new("F");
        f.dpi = 150.0;
        f.panels.push(multi("p1"));
        let r = render(&f, &Flat, Options::default());
        let names: Vec<&str> = r
            .shapes
            .iter()
            .filter_map(|s| match s {
                Shape::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            names.contains(&"DAPI") && names.contains(&"CD8") && names.contains(&"a"),
            "{names:?}"
        );
    }

    #[test]
    fn unreadable_slides_leave_a_grey_panel() {
        let mut f = Figure::new("F");
        f.dpi = 72.0;
        let mut p = he("p1", [0.0, 0.0, 100.0, 100.0]);
        p.slide.uri = "missing".into();
        f.panels.push(p);
        let r = render(&f, &Flat, Options::default());
        assert_eq!(r.info[0].error.as_deref(), Some("no such slide"));
    }
}
