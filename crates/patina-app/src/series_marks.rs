//! Outlines on a scan: the marks of findings drawn over the slice they were
//! made on, and drawing a new one. The page around the canvas keeps the
//! findings (`/api/v1/projects/{p}/findings`); the slice viewer shows the
//! marks it is given (`series.marks`) and hands back what a person draws
//! (`series.draw`), in the slice's own pixels.

use egui::{Color32, Pos2, Rect, Stroke, Vec2};
use patina_api::{Value, json};
use patina_radiology::Series;
use serde::Deserialize;

/// Most points kept of a freehand outline.
const MOST_POINTS: usize = 1000;
/// Freehand points are at least this far apart, in screen points.
const STEP: f32 = 2.0;
/// A shape smaller than this on screen was a click, not a drawing.
const LEAST: f32 = 6.0;
/// How near a click must be to a line to pick it, in screen points.
const NEAR: f32 = 8.0;

/// One mark of a finding, on one slice.
#[derive(Debug, Clone, Deserialize)]
pub struct Mark {
    /// What the page calls it.
    pub id: String,
    /// Series Instance UID.
    pub series: String,
    /// SOP Instance UID of its slice.
    pub instance: String,
    /// Column and row in the slice's pixels.
    pub points: Vec<[f64; 2]>,
    #[serde(default = "yes")]
    pub closed: bool,
    #[serde(default)]
    pub name: String,
    /// `#rrggbb`.
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub selected: bool,
}

fn yes() -> bool {
    true
}

impl Mark {
    fn color(&self) -> Color32 {
        Color32::from_hex(&self.color).unwrap_or(Color32::from_rgb(255, 178, 36))
    }
}

/// What the next drag over the scan draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Ellipse,
    Rectangle,
    Freehand,
    Line,
}

impl Shape {
    const ALL: [Self; 4] = [Self::Ellipse, Self::Rectangle, Self::Freehand, Self::Line];

    pub fn name(self) -> &'static str {
        match self {
            Self::Ellipse => "ellipse",
            Self::Rectangle => "rectangle",
            Self::Freehand => "freehand",
            Self::Line => "line",
        }
    }

    /// `none` is no shape.
    pub fn parse(s: &str) -> Result<Option<Self>, String> {
        if s == "none" {
            return Ok(None);
        }
        Self::ALL
            .into_iter()
            .find(|x| x.name() == s)
            .map(Some)
            .ok_or_else(|| {
                format!("unknown shape {s:?}: use ellipse, rectangle, freehand, line or none")
            })
    }

    /// The outline a drag along `path` makes.
    fn outline(self, path: &[[f64; 2]]) -> Vec<[f64; 2]> {
        let (Some(&a), Some(&b)) = (path.first(), path.last()) else {
            return Vec::new();
        };
        match self {
            Self::Freehand => path.to_vec(),
            Self::Line => vec![a, b],
            Self::Rectangle => vec![a, [b[0], a[1]], b, [a[0], b[1]]],
            Self::Ellipse => {
                let c = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
                let r = [(b[0] - a[0]) / 2.0, (b[1] - a[1]) / 2.0];
                (0..64)
                    .map(|i| {
                        let t = f64::from(i) / 64.0 * std::f64::consts::TAU;
                        [c[0] + r[0] * t.cos(), c[1] + r[1] * t.sin()]
                    })
                    .collect()
            }
        }
    }
}

/// The marks of the open scan, the shape being drawn, and what a person
/// last drew or clicked, numbered so the page sees each once.
#[derive(Debug, Default)]
pub struct Marks {
    pub list: Vec<Mark>,
    pub shape: Option<Shape>,
    path: Vec<[f64; 2]>,
    drawn: Option<Value>,
    picked: Option<Value>,
    count: u64,
}

/// Slice pixels to screen, for an image drawn at `img`.
struct Place {
    img: Rect,
    size: Vec2,
}

impl Place {
    fn new(s: &Series, img: Rect) -> Self {
        Self {
            img,
            size: Vec2::new(s.cols as f32, s.rows as f32),
        }
    }

    fn screen(&self, [x, y]: [f64; 2]) -> Pos2 {
        self.img.min + Vec2::new(x as f32, y as f32) / self.size * self.img.size()
    }

    /// The nearest place on the slice.
    fn pixel(&self, p: Pos2) -> [f64; 2] {
        let v = (p - self.img.min) / self.img.size() * self.size;
        [
            f64::from(v.x.clamp(0.0, self.size.x)),
            f64::from(v.y.clamp(0.0, self.size.y)),
        ]
    }

    fn outline(&self, points: &[[f64; 2]]) -> Vec<Pos2> {
        points.iter().map(|&p| self.screen(p)).collect()
    }
}

fn extent(p: &[Pos2]) -> f32 {
    Rect::from_points(p).size().length()
}

fn to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 {
        ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a + ab * t).distance(p)
}

/// Whether a click at `p` means this outline: inside it or by its edge.
fn hit(p: Pos2, pts: &[Pos2], closed: bool) -> bool {
    let n = pts.len();
    let ends = if closed { n } else { n.saturating_sub(1) };
    let mut inside = false;
    for i in 0..ends {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        if to_segment(p, a, b) <= NEAR {
            return true;
        }
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
    }
    closed && inside
}

impl Marks {
    /// Take the marks a page gives, or say what is wrong with them.
    pub fn set(&mut self, args: &Value) -> Result<(), String> {
        let list: Vec<Mark> =
            serde_json::from_value(args["marks"].clone()).map_err(|e| format!("marks: {e}"))?;
        if let Some(m) = list
            .iter()
            .find(|m| m.points.len() < 2 || m.points.iter().flatten().any(|v| !v.is_finite()))
        {
            return Err(format!("mark {:?} needs two points or more", m.id));
        }
        self.list = list;
        Ok(())
    }

    pub fn draw(&mut self, shape: Option<Shape>) {
        self.shape = shape;
        self.path.clear();
    }

    pub fn json(&self) -> Value {
        json!({
            "draw": self.shape.map(Shape::name),
            "drawn": self.drawn,
            "picked": self.picked,
        })
    }

    fn on<'a>(&'a self, s: &'a Series, slice: usize) -> impl Iterator<Item = &'a Mark> {
        let instance = s.slices.get(slice).map(|x| x.sop_instance_uid.as_str());
        self.list
            .iter()
            .filter(move |m| m.series == s.series_instance_uid && Some(&*m.instance) == instance)
    }

    /// Where a mark is: its slice, when `s` has it.
    pub fn slice_of(&self, id: &str, s: &Series) -> Option<usize> {
        let m = self.list.iter().find(|m| m.id == id)?;
        (m.series == s.series_instance_uid)
            .then(|| {
                s.slices
                    .iter()
                    .position(|x| x.sop_instance_uid == m.instance)
            })
            .flatten()
    }

    /// The slices of `s` that carry a mark, with its colour.
    pub fn slices<'a>(&'a self, s: &'a Series) -> impl Iterator<Item = (usize, Color32)> + 'a {
        self.list
            .iter()
            .filter_map(|m| Some((self.slice_of(&m.id, s)?, m.color())))
    }

    /// A press, drag or release while a shape is picked; true if it was
    /// used, so the scan neither scrolls nor changes contrast.
    pub fn input(&mut self, resp: &egui::Response, s: &Series, slice: usize, img: Rect) -> bool {
        let Some(shape) = self.shape else {
            if resp.clicked()
                && let Some(p) = resp.interact_pointer_pos()
            {
                self.pick(p, s, slice, img);
            }
            return false;
        };
        let place = Place::new(s, img);
        if resp.drag_started_by(egui::PointerButton::Primary) {
            self.path.clear();
            // Where the press was, not where it had got to when it became
            // a drag.
            if let Some(p) = resp.ctx.input(|i| i.pointer.press_origin()) {
                self.path.push(place.pixel(p));
            }
        }
        if resp.dragged_by(egui::PointerButton::Primary)
            && !self.path.is_empty()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let far = self
                .path
                .last()
                .is_none_or(|&q| place.screen(q).distance(p) >= STEP);
            if shape != Shape::Freehand {
                self.path.truncate(1);
                self.path.push(place.pixel(p));
            } else if far && self.path.len() < MOST_POINTS {
                self.path.push(place.pixel(p));
            }
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) {
            let points = shape.outline(&std::mem::take(&mut self.path));
            let least = if shape == Shape::Line { 2 } else { 3 };
            if points.len() >= least && extent(&place.outline(&points)) >= LEAST {
                self.count += 1;
                let [row, col] = s.pixel_spacing;
                self.drawn = Some(json!({
                    "n": self.count,
                    "series": s.series_instance_uid,
                    "instance": s.slices.get(slice).map(|x| &x.sop_instance_uid),
                    "slice": slice,
                    "closed": shape != Shape::Line,
                    "points": points.iter()
                        .map(|p| p.map(|v| (v * 100.0).round() / 100.0))
                        .collect::<Vec<_>>(),
                    "spacing": (row > 0.0 && col > 0.0).then_some([row, col]),
                }));
                self.shape = None;
            }
        }
        true
    }

    /// Say which mark a click is on: the smallest, or none.
    fn pick(&mut self, at: Pos2, s: &Series, slice: usize, img: Rect) {
        let place = Place::new(s, img);
        let id = self
            .on(s, slice)
            .map(|m| (m, place.outline(&m.points)))
            .filter(|(m, p)| hit(at, p, m.closed))
            .min_by(|a, b| extent(&a.1).total_cmp(&extent(&b.1)))
            .map(|(m, _)| m.id.clone());
        self.count += 1;
        self.picked = Some(json!({ "n": self.count, "id": id }));
    }

    /// Two fingers came down: what one of them had begun is not a shape.
    pub fn cancel(&mut self) {
        self.path.clear();
    }

    pub fn paint(&self, painter: &egui::Painter, s: &Series, slice: usize, img: Rect) {
        let place = Place::new(s, img);
        for m in self.on(s, slice) {
            let pts = place.outline(&m.points);
            line(painter, &pts, m.closed, m.color(), m.selected);
            if extent(&pts) > 40.0 && !m.name.is_empty() {
                label(painter, &pts, &m.name, m.color());
            }
        }
        if let Some(shape) = self.shape {
            let pts = place.outline(&shape.outline(&self.path));
            if pts.len() > 1 {
                let color = Color32::from_rgb(140, 201, 185);
                line(painter, &pts, shape != Shape::Line, color, true);
            }
        }
    }
}

fn line(painter: &egui::Painter, pts: &[Pos2], closed: bool, color: Color32, strong: bool) {
    let w = if strong { 3.0 } else { 2.0 };
    for (w, c) in [(w + 2.0, Color32::from_black_alpha(150)), (w, color)] {
        crate::annotate::outline(painter, pts, closed, Stroke::new(w, c));
    }
}

/// The finding's name above its outline, within the view.
fn label(painter: &egui::Painter, pts: &[Pos2], name: &str, color: Color32) {
    let font = egui::FontId::proportional(13.0);
    let short: String = if name.chars().count() > 40 {
        name.chars().take(39).chain(['…']).collect()
    } else {
        name.to_owned()
    };
    let g = painter.layout_no_wrap(short, font, color);
    let clip = painter.clip_rect().shrink(4.0);
    let r = Rect::from_points(pts);
    let size = g.size() + Vec2::new(10.0, 4.0);
    let x = (r.center().x - size.x / 2.0).clamp(clip.min.x, (clip.max.x - size.x).max(clip.min.x));
    let y = (r.min.y - size.y - 4.0).max(clip.min.y);
    let bg = Rect::from_min_size(Pos2::new(x, y), size);
    painter.rect_filled(bg, 4.0, Color32::from_black_alpha(170));
    painter.galley(bg.min + Vec2::new(5.0, 2.0), g, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_picks_an_outline_by_its_inside_and_a_line_by_its_length() {
        let sq = [(0., 0.), (100., 0.), (100., 100.), (0., 100.)].map(|(x, y)| Pos2::new(x, y));
        assert!(hit(Pos2::new(50.0, 50.0), &sq, true));
        assert!(hit(Pos2::new(105.0, 50.0), &sq, true));
        assert!(!hit(Pos2::new(120.0, 50.0), &sq, true));
        let ab = &sq[..2];
        assert!(hit(Pos2::new(50.0, 5.0), ab, false));
        assert!(!hit(Pos2::new(50.0, 40.0), ab, false));
    }

    #[test]
    fn shapes_come_from_the_drag() {
        let path = [[10.0, 10.0], [50.0, 90.0], [30.0, 20.0]];
        assert_eq!(Shape::Line.outline(&path), [[10.0, 10.0], [30.0, 20.0]]);
        assert_eq!(Shape::Freehand.outline(&path), path);
        assert_eq!(Shape::Rectangle.outline(&path)[1], [30.0, 10.0]);
        let e = Shape::Ellipse.outline(&path);
        assert_eq!((e.len(), e[0]), (64, [30.0, 15.0]));
        assert_eq!(Shape::parse("none"), Ok(None));
        assert!(Shape::parse("star").is_err());
    }
}
