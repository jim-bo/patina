//! Overlays as a display list, drawn onto the raster or written as SVG.

use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

/// One overlay, in page pixels.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// A rectangle, filled (RGBA) and/or outlined (RGB, width).
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: Option<[u8; 4]>,
        stroke: Option<([u8; 3], f32)>,
    },
    Line {
        from: [f32; 2],
        to: [f32; 2],
        color: [u8; 3],
        width: f32,
    },
    /// A filled polygon.
    Polygon {
        points: Vec<[f32; 2]>,
        color: [u8; 3],
    },
    /// Text with its baseline starting at (`x`, `y`).
    Text {
        x: f32,
        y: f32,
        text: String,
        em_px: f32,
        color: [u8; 3],
        bold: bool,
    },
}

/// An arrow from `from` to `to` (the head), as a shaft and a head.
pub fn arrow(from: [f32; 2], to: [f32; 2], color: [u8; 3], width: f32) -> Vec<Shape> {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
    let (ux, uy) = (dx / len, dy / len);
    let head = (width * 4.5).min(len * 0.6);
    let base = [to[0] - ux * head, to[1] - uy * head];
    let (nx, ny) = (-uy * head * 0.45, ux * head * 0.45);
    vec![
        Shape::Line {
            from,
            to: base,
            color,
            width,
        },
        Shape::Polygon {
            points: vec![
                to,
                [base[0] + nx, base[1] + ny],
                [base[0] - nx, base[1] - ny],
            ],
            color,
        },
    ]
}

fn paint(c: [u8; 3], a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], a);
    p.anti_alias = true;
    p
}

/// Draw `shapes` onto `pm`.
pub fn draw(pm: &mut Pixmap, shapes: &[Shape]) {
    for s in shapes {
        match s {
            Shape::Rect {
                x,
                y,
                w,
                h,
                fill,
                stroke,
            } => {
                if let Some(f) = fill
                    && let Some(r) = tiny_skia::Rect::from_xywh(*x, *y, *w, *h)
                {
                    pm.fill_rect(
                        r,
                        &paint([f[0], f[1], f[2]], f[3]),
                        Transform::identity(),
                        None,
                    );
                }
                if let Some((c, width)) = stroke {
                    // Inside the box, so a frame never spills into the gutter.
                    let i = width / 2.0;
                    if let Some(r) = tiny_skia::Rect::from_xywh(
                        x + i,
                        y + i,
                        (w - width).max(0.5),
                        (h - width).max(0.5),
                    ) {
                        let path = PathBuilder::from_rect(r);
                        let st = Stroke {
                            width: *width,
                            ..Stroke::default()
                        };
                        pm.stroke_path(&path, &paint(*c, 255), &st, Transform::identity(), None);
                    }
                }
            }
            Shape::Line {
                from,
                to,
                color,
                width,
            } => {
                let mut pb = PathBuilder::new();
                pb.move_to(from[0], from[1]);
                pb.line_to(to[0], to[1]);
                if let Some(path) = pb.finish() {
                    let st = Stroke {
                        width: *width,
                        ..Stroke::default()
                    };
                    pm.stroke_path(&path, &paint(*color, 255), &st, Transform::identity(), None);
                }
            }
            Shape::Polygon { points, color } => {
                let mut pb = PathBuilder::new();
                for (i, p) in points.iter().enumerate() {
                    if i == 0 {
                        pb.move_to(p[0], p[1]);
                    } else {
                        pb.line_to(p[0], p[1]);
                    }
                }
                pb.close();
                if let Some(path) = pb.finish() {
                    pm.fill_path(
                        &path,
                        &paint(*color, 255),
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
            }
            Shape::Text {
                x,
                y,
                text,
                em_px,
                color,
                bold,
            } => {
                let (w, h) = (pm.width() as i32, pm.height() as i32);
                let data = pm.data_mut();
                crate::text::rasterize(text, *x, *y, *em_px, *bold, |px, py, cov| {
                    if px < 0 || py < 0 || px >= w || py >= h {
                        return;
                    }
                    let a = cov.clamp(0.0, 1.0);
                    let i = ((py * w + px) * 4) as usize;
                    for k in 0..3 {
                        let d = f32::from(data[i + k]);
                        data[i + k] = (d + (f32::from(color[k]) - d) * a).round() as u8;
                    }
                    data[i + 3] = 255;
                });
            }
        }
    }
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `shapes` as SVG elements, one per line.
pub fn svg(shapes: &[Shape]) -> String {
    let mut out = String::new();
    for s in shapes {
        let line = match s {
            Shape::Rect {
                x,
                y,
                w,
                h,
                fill,
                stroke,
            } => {
                let f = match fill {
                    Some(f) => format!(
                        r#"fill="{}" fill-opacity="{:.3}""#,
                        hex([f[0], f[1], f[2]]),
                        f32::from(f[3]) / 255.0
                    ),
                    None => r#"fill="none""#.to_owned(),
                };
                match stroke {
                    Some((c, width)) => {
                        let i = width / 2.0;
                        format!(
                            r#"<rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" {f} stroke="{}" stroke-width="{width:.2}"/>"#,
                            x + i,
                            y + i,
                            (w - width).max(0.5),
                            (h - width).max(0.5),
                            hex(*c)
                        )
                    }
                    None => format!(
                        r#"<rect x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" {f}/>"#
                    ),
                }
            }
            Shape::Line {
                from,
                to,
                color,
                width,
            } => format!(
                r#"<line x1="{:.2}" y1="{:.2}" x2="{:.2}" y2="{:.2}" stroke="{}" stroke-width="{width:.2}"/>"#,
                from[0],
                from[1],
                to[0],
                to[1],
                hex(*color)
            ),
            Shape::Polygon { points, color } => {
                let pts: Vec<String> = points
                    .iter()
                    .map(|p| format!("{:.2},{:.2}", p[0], p[1]))
                    .collect();
                format!(
                    r#"<polygon points="{}" fill="{}"/>"#,
                    pts.join(" "),
                    hex(*color)
                )
            }
            Shape::Text {
                x,
                y,
                text,
                em_px,
                color,
                bold,
            } => format!(
                r#"<text x="{x:.2}" y="{y:.2}" font-family="Arial, Helvetica, sans-serif" font-size="{em_px:.2}" font-weight="{}" fill="{}">{}</text>"#,
                if *bold { "bold" } else { "normal" },
                hex(*color),
                esc(text)
            ),
        };
        out.push_str(&line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_strokes_stay_inside_and_fills_cover() {
        let mut pm = Pixmap::new(20, 20).unwrap();
        pm.fill(tiny_skia::Color::WHITE);
        draw(
            &mut pm,
            &[Shape::Rect {
                x: 5.0,
                y: 5.0,
                w: 10.0,
                h: 10.0,
                fill: None,
                stroke: Some(([255, 0, 0], 2.0)),
            }],
        );
        let at = |x: u32, y: u32| pm.pixel(x, y).unwrap().demultiply();
        assert_eq!(
            (at(5, 10).red(), at(5, 10).green()),
            (255, 0),
            "left edge is red"
        );
        assert_eq!(at(4, 10).green(), 255, "nothing outside the box");
        assert_eq!(at(10, 10).green(), 255, "the middle is empty");
    }

    #[test]
    fn svg_escapes_text() {
        let s = svg(&[Shape::Text {
            x: 1.0,
            y: 2.0,
            text: "H&E <b>".into(),
            em_px: 10.0,
            color: [0, 0, 0],
            bold: true,
        }]);
        assert!(s.contains("H&amp;E &lt;b&gt;"));
        assert!(s.contains(r#"font-weight="bold""#));
    }

    #[test]
    fn arrows_point_at_their_head() {
        let a = arrow([0.0, 0.0], [100.0, 0.0], [0, 0, 0], 2.0);
        let Shape::Polygon { points, .. } = &a[1] else {
            panic!()
        };
        assert_eq!(points[0], [100.0, 0.0]);
        assert!(points[1][0] < 100.0);
    }
}
