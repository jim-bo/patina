//! Outlines on a scan: the marks of findings drawn over the slice they were
//! made on, and drawing a new one. The page around the canvas keeps the
//! findings (`/api/v1/projects/{p}/findings`); the slice viewer shows the
//! marks it is given (`series.marks`) and hands back what a person draws
//! (`series.draw`), in the slice's own pixels.
//!
//! An agent may outline things too. Its outlines are kept apart, so neither
//! takes the other's off, and stay only while the scan is open; the page
//! lists them from `series.agent-marks`.

use egui::{Color32, Pos2, Rect, Stroke, Vec2};
use patina_api::{Value, json};
use patina_radiology::Series;
use serde::Deserialize;
use std::sync::Arc;

use crate::series_names::Name;

/// Most points kept of a freehand outline.
const MOST_POINTS: usize = 1000;
/// Freehand points are at least this far apart, in screen points.
const STEP: f32 = 2.0;
/// A shape smaller than this on screen was a click, not a drawing.
const LEAST: f32 = 6.0;
/// A mark that `opens` does so once it takes up this much of the view's
/// width or height.
const FILLS: f32 = 0.7;
/// An outline narrower than this on screen, on average, encloses nothing.
const NARROW: f32 = 3.0;
/// So does a freehand line whose ends are far apart, if joining them gives a
/// shape narrower than this share of its length: a nearly straight stroke.
const STRAIGHT: f32 = 0.1;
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
    /// Zooming in on it leads somewhere: the page hears when it fills the
    /// view (`inside`). A slide's box on the scan is one.
    #[serde(default)]
    pub opens: bool,
    /// A program placed it and nobody has checked it: drawn in dashes.
    #[serde(default)]
    pub dashed: bool,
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
    /// A box of a given size, put down whole with a click: a slide's.
    Place,
}

impl Shape {
    const ALL: [Self; 5] = [
        Self::Ellipse,
        Self::Rectangle,
        Self::Freehand,
        Self::Line,
        Self::Place,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Ellipse => "ellipse",
            Self::Rectangle => "rectangle",
            Self::Freehand => "freehand",
            Self::Line => "line",
            Self::Place => "place",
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
                format!(
                    "unknown shape {s:?}: use ellipse, rectangle, freehand, line, place or none"
                )
            })
    }

    /// What to say of one that encloses nothing.
    fn why_not_kept(self) -> &'static str {
        match self {
            Self::Freehand => {
                "Not kept: that line encloses nothing. Draw all the way around the lesion, or use the ruler to measure a length."
            }
            _ => {
                "Not kept: that outline encloses nothing. Drag from one corner to the opposite one, or use the ruler to measure a length."
            }
        }
    }

    /// The outline a drag along `path` makes.
    fn outline(self, path: &[[f64; 2]]) -> Vec<[f64; 2]> {
        let (Some(&a), Some(&b)) = (path.first(), path.last()) else {
            return Vec::new();
        };
        match self {
            Self::Freehand | Self::Place => path.to_vec(),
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
    /// Those an agent put here.
    agent: Vec<Mark>,
    agent_hidden: bool,
    /// Counts changes to the agent's, so the page reads them again.
    agent_rev: u64,
    pub shape: Option<Shape>,
    path: Vec<[f64; 2]>,
    /// Width and height of the box [`Shape::Place`] puts down, in the
    /// slice's pixels.
    size: [f64; 2],
    drawn: Option<Value>,
    /// Why the last shape was not kept, until someone is told.
    refused: Option<String>,
    picked: Option<Value>,
    /// The mark that `opens` and fills the view.
    inside: Option<String>,
    count: u64,
}

/// A box of `size` about `c`, kept on a slice of `of` pixels.
fn boxed(c: [f64; 2], size: [f64; 2], of: [f64; 2]) -> Vec<[f64; 2]> {
    let side = |i: usize| {
        let len = size[i].min(of[i]);
        let from = (c[i] - len / 2.0).clamp(0.0, of[i] - len);
        (from, from + len)
    };
    let ((l, r), (t, b)) = (side(0), side(1));
    vec![[l, t], [r, t], [r, b], [l, b]]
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

    fn size(&self) -> [f64; 2] {
        [f64::from(self.size.x), f64::from(self.size.y)]
    }

    fn outline(&self, points: &[[f64; 2]]) -> Vec<Pos2> {
        points.iter().map(|&p| self.screen(p)).collect()
    }
}

fn extent(p: &[Pos2]) -> f32 {
    Rect::from_points(p).size().length()
}

/// Whether an outline has next to nothing inside: its width, averaged over
/// its longest diameter, is next to nothing.
fn encloses_nothing(p: &[Pos2], freehand: bool) -> bool {
    let (Some(first), Some(last)) = (p.first(), p.last()) else {
        return true;
    };
    let next = p.iter().cycle().skip(1);
    // About the first point, so that no large numbers cancel out.
    let twice: f32 = (p.iter().zip(next))
        .map(|(a, b)| {
            let (a, b) = (*a - *first, *b - *first);
            a.x * b.y - b.x * a.y
        })
        .sum();
    let longest = (p.iter().enumerate())
        .flat_map(|(i, a)| p[i + 1..].iter().map(move |b| a.distance(*b)))
        .fold(0.0, f32::max);
    let width = twice.abs() / 2.0 / longest.max(1.0);
    let open = freehand && first.distance(*last) > longest / 2.0;
    width < NARROW || (open && width < STRAIGHT * longest)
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
    /// Take the marks the page gives, or say what is wrong with them.
    pub fn set(&mut self, args: &Value) -> Result<(), String> {
        self.list = Self::read(args)?;
        Ok(())
    }

    /// Take an agent's outlines on `all`, the open scan's series, in place
    /// of those it gave before. They must be on it: one that isn't would be
    /// neither drawn nor listed.
    pub fn set_agent(&mut self, args: &Value, all: &[Arc<Series>]) -> Result<(), String> {
        let list = Self::read(args)?;
        for (i, m) in list.iter().enumerate() {
            if list[..i].iter().any(|x| x.id == m.id) {
                return Err(format!("two marks have the id {:?}", m.id));
            }
            if place_of(m, all).is_none() {
                return Err(format!(
                    "mark {:?} is not on this scan: take series (series_instance_uid) and instance (sop_instance_uid) from series.state on its slice",
                    m.id
                ));
            }
        }
        self.agent = list;
        self.agent_hidden = false;
        self.agent_rev += 1;
        Ok(())
    }

    /// Hide or show an agent's outlines, or take some off.
    pub fn change_agent(&mut self, args: &Value) -> Result<(), String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Change {
            visible: Option<bool>,
            #[serde(default)]
            remove: Vec<String>,
        }
        if args.as_object().is_none_or(serde_json::Map::is_empty) {
            return Ok(());
        }
        let c: Change = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
        if let Some(on) = c.visible {
            self.agent_hidden = !on;
        }
        self.agent.retain(|m| !c.remove.contains(&m.id));
        self.agent_rev += 1;
        Ok(())
    }

    /// An agent's outlines, with where each is and the scale to measure it.
    pub fn agent_json(&self, all: &[Arc<Series>]) -> Value {
        let marks: Vec<Value> = self
            .agent
            .iter()
            .filter_map(|m| {
                let (i, slice) = place_of(m, all)?;
                let [r, g, b, _] = m.color().to_array();
                Some(json!({
                    "id": m.id, "name": m.name, "color": format!("#{r:02x}{g:02x}{b:02x}"),
                    "selected": m.selected, "closed": m.closed, "points": m.points,
                    "series": m.series, "instance": m.instance,
                    "series_index": i, "slice": slice,
                    "spacing": all[i].pixel_spacing,
                }))
            })
            .collect();
        json!({ "marks": marks, "visible": !self.agent_hidden })
    }

    /// Make one of the agent's outlines the one picked, or none.
    pub fn select_agent(&mut self, id: Option<&str>) {
        for m in &mut self.agent {
            let on = Some(&*m.id) == id;
            self.agent_rev += u64::from(m.selected != on);
            m.selected = on;
        }
        if id.is_some() {
            self.agent_hidden = false;
        }
    }

    /// The series and slice of `all` a mark is on, and whether it is an
    /// agent's.
    pub fn find(&self, id: &str, all: &[Arc<Series>]) -> Option<(usize, usize, bool)> {
        let on = |list: &[Mark], agent| {
            let m = list.iter().find(|m| m.id == id)?;
            place_of(m, all).map(|(i, k)| (i, k, agent))
        };
        on(&self.list, false).or_else(|| on(&self.agent, true))
    }

    /// Every mark shown: findings', then an agent's.
    fn shown(&self) -> impl Iterator<Item = (&Mark, bool)> {
        let agent = if self.agent_hidden {
            &[][..]
        } else {
            &self.agent
        };
        let findings = self.list.iter().map(|m| (m, false));
        findings.chain(agent.iter().map(|m| (m, true)))
    }

    fn read(args: &Value) -> Result<Vec<Mark>, String> {
        let list: Vec<Mark> =
            serde_json::from_value(args["marks"].clone()).map_err(|e| format!("marks: {e}"))?;
        if let Some(m) = list
            .iter()
            .find(|m| m.points.len() < 2 || m.points.iter().flatten().any(|v| !v.is_finite()))
        {
            return Err(format!("mark {:?} needs two points or more", m.id));
        }
        Ok(list)
    }

    pub fn draw(&mut self, shape: Option<Shape>) {
        self.shape = shape;
        self.path.clear();
    }

    /// Let the person put down a box of this many pixels.
    pub fn place(&mut self, size: [f64; 2]) {
        self.size = size;
        self.draw(Some(Shape::Place));
    }

    /// Note which mark that `opens` fills `view`, whose middle is inside
    /// it. `most`: the image can't be zoomed further, so a small one counts
    /// as soon as it is in the middle.
    pub fn look_inside(&mut self, s: &Series, slice: usize, img: Rect, view: Rect, most: bool) {
        let place = Place::new(s, img);
        let fills = |m: &Mark| {
            let r = Rect::from_points(&place.outline(&m.points));
            let share = (r.width() / view.width()).max(r.height() / view.height());
            r.contains(view.center()) && (most || share >= FILLS)
        };
        let inside = self
            .on(s, slice)
            .find(|(m, agent)| m.opens && !agent && fills(m))
            .map(|(m, _)| m.id.clone());
        self.inside = inside;
    }

    /// The view moved off whatever mark filled it.
    pub fn look_away(&mut self) {
        self.inside = None;
    }

    /// The middle and size of a mark, in the slice's pixels.
    pub fn bounds(&self, id: &str) -> Option<([f64; 2], [f64; 2])> {
        let m = self.list.iter().chain(&self.agent).find(|m| m.id == id)?;
        let side = |i: usize| {
            let v = m.points.iter().map(|p| p[i]);
            let (lo, hi) = (
                v.clone().fold(f64::MAX, f64::min),
                v.fold(f64::MIN, f64::max),
            );
            ((lo + hi) / 2.0, hi - lo)
        };
        let ((x, w), (y, h)) = (side(0), side(1));
        Some(([x, y], [w, h]))
    }

    /// Why the last shape was not kept, once.
    pub fn take_refused(&mut self) -> Option<String> {
        self.refused.take()
    }

    /// What was drawn, for the page to keep.
    fn finish(&mut self, s: &Series, slice: usize, points: &[[f64; 2]], closed: bool) {
        self.count += 1;
        self.drawn = Some(json!({
            "n": self.count,
            "series": s.series_instance_uid,
            "instance": s.slices.get(slice).map(|x| &x.sop_instance_uid),
            "slice": slice,
            "closed": closed,
            "points": points.iter()
                .map(|p| p.map(|v| (v * 100.0).round() / 100.0))
                .collect::<Vec<_>>(),
            "spacing": s.pixel_spacing,
        }));
        self.shape = None;
    }

    pub fn json(&self) -> Value {
        json!({
            "draw": self.shape.map(Shape::name),
            "drawn": self.drawn,
            "picked": self.picked,
            "inside": self.inside,
            "agent": { "n": self.agent_rev, "count": self.agent.len() },
        })
    }

    fn on<'a>(
        &'a self,
        s: &'a Series,
        slice: usize,
    ) -> impl Iterator<Item = (&'a Mark, bool)> + 'a {
        let instance = s.slices.get(slice).map(|x| x.sop_instance_uid.as_str());
        self.shown().filter(move |(m, _)| {
            m.series == s.series_instance_uid && Some(&*m.instance) == instance
        })
    }

    /// The slices of `s` that carry a mark, with its colour.
    pub fn slices<'a>(&'a self, s: &'a Series) -> impl Iterator<Item = (usize, Color32)> + 'a {
        self.shown()
            .filter_map(|(m, _)| Some((slice_in(m, s)?, m.color())))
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
        if shape == Shape::Place {
            // Under the pointer until it is let go; a finger shows it from
            // when it comes down.
            if let Some(p) = resp.interact_pointer_pos().or(resp.hover_pos()) {
                self.path = vec![place.pixel(p)];
            }
            let down = resp.clicked() || resp.drag_stopped_by(egui::PointerButton::Primary);
            if down && let Some(&c) = self.path.first() {
                let points = boxed(c, self.size, place.size());
                self.path.clear();
                self.finish(s, slice, &points, true);
            }
            return true;
        }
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
            let on_screen = place.outline(&points);
            if points.len() < least || extent(&on_screen) < LEAST {
                // A click.
            } else if shape != Shape::Line && encloses_nothing(&on_screen, shape == Shape::Freehand)
            {
                // The tool stays, to draw it again.
                self.refused = Some(shape.why_not_kept().to_owned());
            } else {
                self.finish(s, slice, &points, shape != Shape::Line);
            }
        }
        true
    }

    /// Say which mark a click is on: the smallest, or none.
    fn pick(&mut self, at: Pos2, s: &Series, slice: usize, img: Rect) {
        let place = Place::new(s, img);
        let hit = self
            .on(s, slice)
            .map(|(m, agent)| (m, agent, place.outline(&m.points)))
            .filter(|(m, _, p)| hit(at, p, m.closed))
            .min_by(|a, b| extent(&a.2).total_cmp(&extent(&b.2)))
            .map(|(m, agent, _)| (m.id.clone(), agent));
        let (id, agent) = match hit {
            Some((id, true)) => (None, Some(id)),
            Some((id, false)) => (Some(id), None),
            None => (None, None),
        };
        self.select_agent(agent.as_deref());
        self.count += 1;
        self.picked = Some(json!({ "n": self.count, "id": id }));
    }

    /// Two fingers came down: what one of them had begun is not a shape.
    pub fn cancel(&mut self) {
        self.path.clear();
    }

    /// Draw the marks, and give back their names to write over them, the
    /// picked one's first.
    pub fn paint(&self, painter: &egui::Painter, s: &Series, slice: usize, img: Rect) -> Vec<Name> {
        let place = Place::new(s, img);
        let mut names = Vec::new();
        for (m, _) in self.on(s, slice) {
            let pts = place.outline(&m.points);
            if m.dashed {
                let w = if m.selected { 3.0 } else { 2.0 };
                for (w, c) in [(w + 2.0, Color32::from_black_alpha(150)), (w, m.color())] {
                    crate::series_outlines::dashed(painter, &pts, Stroke::new(w, c));
                }
            } else {
                line(painter, &pts, m.closed, m.color(), m.selected);
            }
            if (extent(&pts) > 40.0 || m.selected) && !m.name.is_empty() {
                let name = Name {
                    of: Rect::from_points(&pts),
                    text: short(&m.name),
                    color: m.color(),
                };
                names.push((!m.selected, name));
            }
        }
        if let Some(shape) = self.shape {
            let pts = match (shape, self.path.first()) {
                (Shape::Place, Some(&c)) => place.outline(&boxed(c, self.size, place.size())),
                _ => place.outline(&shape.outline(&self.path)),
            };
            if pts.len() > 1 {
                let color = Color32::from_rgb(140, 201, 185);
                line(painter, &pts, shape != Shape::Line, color, true);
            }
        }
        names.sort_by_key(|(later, _)| *later);
        names.into_iter().map(|(_, n)| n).collect()
    }
}

/// The slice of `s` a mark is on.
fn slice_in(m: &Mark, s: &Series) -> Option<usize> {
    if m.series != s.series_instance_uid {
        return None;
    }
    s.slices
        .iter()
        .position(|x| x.sop_instance_uid == m.instance)
}

/// The series of `all` and its slice a mark is on.
fn place_of(m: &Mark, all: &[Arc<Series>]) -> Option<(usize, usize)> {
    all.iter()
        .enumerate()
        .find_map(|(i, s)| Some((i, slice_in(m, s)?)))
}

fn line(painter: &egui::Painter, pts: &[Pos2], closed: bool, color: Color32, strong: bool) {
    let w = if strong { 3.0 } else { 2.0 };
    for (w, c) in [(w + 2.0, Color32::from_black_alpha(150)), (w, color)] {
        crate::annotate::outline(painter, pts, closed, Stroke::new(w, c));
    }
}

/// A name short enough to write beside its outline.
fn short(name: &str) -> String {
    if name.chars().count() > 40 {
        name.chars().take(39).chain(['…']).collect()
    } else {
        name.to_owned()
    }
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
    fn a_line_that_goes_nowhere_encloses_nothing() {
        let wobbly = |i: i32| Pos2::new(4.0 * i as f32, 3.0 * (i as f32 * 0.7).sin());
        let stroke: Vec<Pos2> = (0..50).map(wobbly).collect();
        assert!(encloses_nothing(&stroke, true));
        // There and back again.
        let back: Vec<Pos2> = (0..50).chain((0..50).rev()).map(wobbly).collect();
        assert!(encloses_nothing(&back, true));
        let arc = |r: f32, to: f32| -> Vec<Pos2> {
            (0..=40)
                .map(|i| Pos2::ZERO + r * egui::Vec2::angled(to * i as f32 / 40.0))
                .collect()
        };
        // Bowed a little, as a hand draws a straight line.
        assert!(encloses_nothing(&arc(300.0, 0.5), true));
        // Around a lesion, small ones too, and one left open by a quarter.
        assert!(!encloses_nothing(&arc(100.0, 6.2), true));
        assert!(!encloses_nothing(&arc(5.0, 6.2), true));
        assert!(!encloses_nothing(&arc(100.0, 4.7), true));
        // A thin one, drawn around: 120 by 6.
        let thin = Shape::Ellipse.outline(&[[0.0, 0.0], [120.0, 6.0]]);
        let thin: Vec<Pos2> = (thin.iter())
            .map(|p| Pos2::new(p[0] as f32, p[1] as f32))
            .collect();
        assert!(!encloses_nothing(&thin, true));
        // A box dragged straight across.
        let flat = [(0., 0.), (90., 0.), (90., 1.), (0., 1.)].map(|(x, y)| Pos2::new(x, y));
        assert!(encloses_nothing(&flat, false));
    }

    #[test]
    fn a_placed_box_keeps_its_size_and_stays_on_the_slice() {
        let of = [512.0, 512.0];
        let b = boxed([100.0, 200.0], [30.0, 20.0], of);
        assert_eq!((b[0], b[2]), ([85.0, 190.0], [115.0, 210.0]));
        let b = boxed([510.0, 0.0], [30.0, 20.0], of);
        assert_eq!((b[0], b[2]), ([482.0, 0.0], [512.0, 20.0]));
        let b = boxed([10.0, 10.0], [900.0, 20.0], of);
        assert_eq!((b[0], b[2]), ([0.0, 0.0], [512.0, 20.0]));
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
