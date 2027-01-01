//! Drawing and editing annotations on the canvas, and the annotation UI:
//! the toolbar, the annotation panel and the properties dialog.
//!
//! Nothing here changes annotations directly. Input produces registry
//! commands (`objects.add`, `objects.update`, `objects.translate`,
//! `objects.select`, ...) that the app runs, so a shape drawn by hand lands
//! in the undo history and the action log exactly like one an agent adds.
//! The behaviour follows QuPath (`docs/reference/qupath/annotations.md`).

use egui::{Color32, Pos2, Rect as ERect, Stroke};
use geo::{MultiPolygon, TriangulateEarcut};
use patina_api::{Annotation, Annotations, PathClass, Shape, Tool, Value, json};
use patina_core::annotation::{Pt, brush_segment, difference, union};
use patina_core::people::{Between, Differences};
use patina_core::{Rect, Vec2, Viewport, geojson};

/// A registry command to run, with its arguments.
pub type Edit = (&'static str, Value);

/// Pick distance for clicks and vertex handles, in screen points.
const PICK_PT: f64 = 6.0;
/// Below this size in screen points a dragged box is treated as a slip.
const MIN_DRAG_PT: f64 = 3.0;

const SELECTED: Color32 = Color32::from_rgb(255, 255, 0);

/// A shape being drawn or edited.
#[derive(Debug, Clone)]
enum Drawing {
    /// Rectangle, ellipse or line from `start` to `end`.
    Box { tool: Tool, start: Pt, end: Pt },
    /// Polygon or polyline vertices. `freehand` paths follow a drag.
    Path {
        tool: Tool,
        pts: Vec<Pt>,
        freehand: bool,
        /// Corners that Undo took back, for Redo.
        undone: Vec<Pt>,
    },
    /// A brush or wand stroke building `area`, which replaces `target` if
    /// set.
    Brush {
        target: Option<String>,
        area: MultiPolygon<f64>,
        last: Pt,
        erase: bool,
        wand: bool,
    },
    /// Dragging selected annotations.
    Move {
        ids: Vec<String>,
        start: Pt,
        now: Pt,
    },
    /// Dragging one vertex of an annotation.
    Vertex { id: String, index: usize, pos: Pt },
}

/// Canvas tool state.
#[derive(Debug, Clone)]
pub struct Interaction {
    drawing: Option<Drawing>,
    /// Brush and wand radius in screen points; both scale with zoom.
    pub brush_pt: f32,
    /// Wand sensitivity: how far colours may differ from the clicked one,
    /// in multiples of the colour spread around it. Lower is tighter.
    pub wand_sensitivity: f32,
    /// Opacity of the annotation overlay, 0 to 1.
    pub opacity: f32,
    /// The class picked in the class list.
    pub picked_class: Option<String>,
    /// The class picked when the last point was placed, to see that another
    /// one was picked since.
    pub points_class: Option<Option<String>>,
    /// Text of the "new class" field.
    pub new_class: String,
    /// The layer whose details are open (its id in [`crate::layer_info`]).
    pub info_layer: Option<String>,
    /// The project can only be looked at: shapes are picked, not reshaped.
    pub read_only: bool,
    /// What is switched off, so can't be picked either.
    pub hidden: Hidden,
    /// Who draws, to know their own points from another person's.
    pub me: String,
    /// The one point of a set that was clicked, for Delete.
    point: Option<PickedPoint>,
}

/// One point of a set of points, picked by itself.
#[derive(Debug, Clone, PartialEq)]
struct PickedPoint {
    id: String,
    index: usize,
    /// The set's [`Annotations::edits`] then. After a change the index could
    /// be another point's.
    edits: u64,
}

/// The annotations switched off in the layer list.
#[derive(Debug, Clone, Default)]
pub struct Hidden {
    /// Classes ("" for unclassified).
    pub classes: std::collections::BTreeSet<String>,
    /// Layers, by [`layer_of`].
    pub layers: std::collections::BTreeSet<String>,
    /// People, for the shapes drawn here.
    pub people: std::collections::BTreeSet<String>,
}

impl Hidden {
    /// Whether `a` is drawn, as far as its class, layer and person go.
    pub fn shows(&self, a: &Annotation) -> bool {
        !self.classes.contains(a.class.as_deref().unwrap_or(""))
            && !self.layers.contains(layer_of(a))
            && (self.people.is_empty() || !drawn_by(a).is_some_and(|p| self.people.contains(p)))
    }
}

impl Default for Interaction {
    fn default() -> Self {
        Self {
            drawing: None,
            brush_pt: 24.0,
            wand_sensitivity: patina_core::wand::DEFAULT_SENSITIVITY as f32,
            opacity: 1.0,
            picked_class: None,
            points_class: None,
            new_class: String::new(),
            info_layer: None,
            read_only: false,
            hidden: Hidden::default(),
            me: String::new(),
            point: None,
        }
    }
}

impl Interaction {
    /// Drop any shape being drawn; false when there was none.
    pub fn cancel(&mut self) -> bool {
        self.drawing.take().is_some()
    }

    /// Pick point `index` of the set `id` by itself, or none.
    pub fn pick_point(&mut self, set: &Annotations, point: Option<(&str, usize)>) {
        self.point = point.map(|(id, index)| PickedPoint {
            id: id.to_owned(),
            index,
            edits: set.edits(),
        });
    }

    /// The point picked by itself: its set and which one it is. Only while
    /// that set alone is selected.
    pub fn picked_point<'a>(&self, set: &'a Annotations) -> Option<(&'a Annotation, usize)> {
        let p = self.point.as_ref()?;
        let a = set.primary().filter(|a| a.id == p.id)?;
        let there = matches!(&a.shape, Shape::Points(all) if p.index < all.len());
        (there && set.selected_ids().len() == 1 && set.edits() == p.edits).then_some((a, p.index))
    }

    /// Whether the point picked by itself was just removed from the set that
    /// is still selected: its index is then one past the last.
    pub fn picked_point_went(&self, set: &Annotations) -> bool {
        self.point.as_ref().is_some_and(|p| {
            set.edits() == p.edits
                && set.selected_ids() == [p.id.as_str()]
                && self.picked_point(set).is_none()
        })
    }

    /// How many corners the outline being clicked has, while there is one.
    pub fn corners(&self) -> Option<usize> {
        match &self.drawing {
            Some(Drawing::Path {
                pts,
                freehand: false,
                ..
            }) => Some(pts.len()),
            _ => None,
        }
    }

    /// Whether Redo has a corner to put back.
    pub fn corner_undone(&self) -> bool {
        matches!(&self.drawing, Some(Drawing::Path { undone, .. }) if !undone.is_empty())
    }

    /// Take back the last corner of the outline being clicked, or with
    /// `again` put the last one taken back in its place. False when there is
    /// none.
    pub fn step_corner(&mut self, again: bool) -> bool {
        let Some(Drawing::Path {
            pts,
            freehand: false,
            undone,
            ..
        }) = &mut self.drawing
        else {
            return false;
        };
        let (from, to) = if again { (undone, pts) } else { (pts, undone) };
        let Some(p) = from.pop() else { return false };
        to.push(p);
        if self.corners() == Some(0) {
            self.drawing = None;
        }
        true
    }

    /// Stop drawing. An outline that was clicked and has corners enough comes
    /// back as `objects.add` takes it, so that nothing is lost.
    pub fn stop(&mut self) -> Option<Value> {
        match self.drawing.take()? {
            Drawing::Path {
                tool,
                pts,
                freehand: false,
                ..
            } => finish_path(tool, pts, 0.0).map(|a| with_class(a, self)),
            _ => None,
        }
    }

    /// A shape is being drawn or dragged.
    pub fn under_way(&self) -> bool {
        self.drawing.is_some()
    }

    /// A brush or wand stroke is under way.
    pub fn stroking(&self) -> bool {
        matches!(self.drawing, Some(Drawing::Brush { .. }))
    }
}

/// What the canvas should do with this frame's input besides drawing.
pub struct Outcome {
    /// The primary-button drag should pan the view.
    pub pan: bool,
    /// A double-click should zoom in.
    pub double_click_zoom: bool,
    pub edits: Vec<Edit>,
    /// Why a click did nothing, to be told.
    pub said: Option<String>,
}

fn pt(v: Vec2) -> Pt {
    [v.x, v.y]
}

fn to_slide(vp: &Viewport, screen: Rect, p: Pos2) -> Pt {
    pt(vp.screen_to_slide(Vec2::new(f64::from(p.x), f64::from(p.y)), screen))
}

fn to_screen(vp: &Viewport, screen: Rect, p: Pt) -> Pos2 {
    let s = vp.slide_to_screen(Vec2::new(p[0], p[1]), screen);
    Pos2::new(s.x as f32, s.y as f32)
}

/// Click selection: pick the annotation under `p`, or clear. Of a set of
/// points, whose dots are reached from `dot` away, the point there is picked
/// too.
fn select_at(set: &Annotations, hidden: &Hidden, p: Pt, tol: f64, dot: f64, toggle: bool) -> Edit {
    if let Some((id, point)) = point_at(set.all().iter().rev(), hidden, p, dot).filter(|_| !toggle)
    {
        return ("objects.select", json!({ "ids": [id], "point": point }));
    }
    match set.hit_test_where(p, tol, |a| hidden.shows(a)) {
        Some(a) if toggle => ("objects.select", json!({ "ids": [a.id], "toggle": true })),
        Some(a) => ("objects.select", json!({ "ids": [a.id] })),
        None if toggle => ("objects.select", json!({ "ids": [], "toggle": true })),
        None => ("objects.select", json!({ "ids": [] })),
    }
}

/// The nearest dot of `among` within `reach` of `p`: its set and which of its
/// points it is.
fn point_at<'a>(
    among: impl Iterator<Item = &'a Annotation>,
    hidden: &Hidden,
    p: Pt,
    reach: f64,
) -> Option<(&'a str, usize)> {
    let mut best: Option<(&str, usize, f64)> = None;
    for a in among.filter(|a| a.visible && hidden.shows(a)) {
        let Shape::Points(all) = &a.shape else {
            continue;
        };
        for (i, v) in all.iter().enumerate() {
            let d = (v[0] - p[0]).hypot(v[1] - p[1]);
            if d <= reach && best.is_none_or(|b| d < b.2) {
                best = Some((&a.id, i, d));
            }
        }
    }
    best.map(|(id, i, _)| (id, i))
}

/// Grows the wand region around a level-0 point within a level-0 radius.
/// Arguments: the point, the radius and the sensitivity.
pub type WandFn<'a> = dyn FnMut(Pt, f64, f64) -> Option<MultiPolygon<f64>> + 'a;

/// Handle this frame's pointer input on the canvas. In selection mode
/// (`selecting`) the drawing tools select what lies inside the shape instead
/// of adding it.
#[allow(clippy::too_many_arguments)]
pub fn input(
    it: &mut Interaction,
    tool: Tool,
    selecting: bool,
    resp: &egui::Response,
    ctx: &egui::Context,
    vp: &Viewport,
    screen: Rect,
    set: &Annotations,
    wand: &mut WandFn<'_>,
) -> Outcome {
    let mut out = input_inner(it, tool, selecting, resp, ctx, vp, screen, set, wand);
    // Points are counted one by one: there is no shape to select by.
    if selecting && tool != Tool::Points {
        let toggle = ctx.input(|i| i.modifiers.command);
        for (id, args) in &mut out.edits {
            if *id == "objects.add" {
                let mut a = args.clone();
                if let Some(o) = a.as_object_mut() {
                    o.remove("class");
                    if toggle {
                        o.insert("toggle".into(), true.into());
                    }
                }
                *id = "objects.select-in";
                *args = a;
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn input_inner(
    it: &mut Interaction,
    tool: Tool,
    selecting: bool,
    resp: &egui::Response,
    ctx: &egui::Context,
    vp: &Viewport,
    screen: Rect,
    set: &Annotations,
    wand: &mut WandFn<'_>,
) -> Outcome {
    use egui::PointerButton::Primary;
    let mut out = Outcome {
        pan: false,
        double_click_zoom: true,
        edits: Vec::new(),
        said: None,
    };
    let (mods, space, origin) = ctx.input(|i| {
        (
            i.modifiers,
            i.key_down(egui::Key::Space),
            i.pointer.press_origin(),
        )
    });
    let tol = PICK_PT / vp.zoom;
    // A finger is less exact than a mouse.
    let finger = ctx.input(|i| i.any_touches() || i.has_touch_screen());
    let dot = if finger { FINGER_PICK_PT } else { PICK_PT } / vp.zoom;
    let here = resp.interact_pointer_pos().map(|p| to_slide(vp, screen, p));
    let start = origin.map(|p| to_slide(vp, screen, p));
    // Two fingers move and zoom the slide, whatever tool is in hand. What the
    // first one had begun is dropped; a polygon's points so far are kept.
    if ctx.multi_touch().is_some() {
        if !matches!(
            it.drawing,
            Some(Drawing::Path {
                freehand: false,
                ..
            })
        ) {
            it.drawing = None;
        }
        out.pan = true;
        out.double_click_zoom = false;
        return out;
    }
    // Space is a temporary Move tool that only pans, as in QuPath.
    let tool = if space { None } else { Some(tool) };

    match tool {
        None => out.pan = true,
        Some(Tool::Move) => {
            if resp.drag_started_by(Primary)
                && let Some(s) = start
            {
                it.drawing = if it.read_only {
                    None
                } else {
                    // An outline whose edge is out of view is not what a drag
                    // inside it is about, and nothing would show it moving.
                    let touched = ctx.input(|i| i.any_touches());
                    let seen = |a: &Annotation| !touched && in_view(&a.shape, vp, screen);
                    begin_move(set, &it.hidden, s, tol, dot, seen)
                };
            }
            match &mut it.drawing {
                Some(Drawing::Move { now, .. }) | Some(Drawing::Vertex { pos: now, .. }) => {
                    if let Some(h) = here {
                        *now = h;
                    }
                }
                _ => out.pan = true,
            }
            if resp.drag_stopped_by(Primary) {
                match it.drawing.take() {
                    Some(Drawing::Move { ids, start, now }) => {
                        let (dx, dy) = (now[0] - start[0], now[1] - start[1]);
                        if dx != 0.0 || dy != 0.0 {
                            out.edits.push((
                                "objects.translate",
                                json!({ "ids": ids, "dx": dx, "dy": dy }),
                            ));
                        }
                    }
                    Some(Drawing::Vertex { id, index, pos }) => {
                        if let Some(a) = set.get(&id) {
                            let mut shape = a.shape.clone();
                            shape.move_vertex(index, pos);
                            out.edits.push(match &shape {
                                // Says that one of them moved.
                                Shape::Points(_) => (
                                    "objects.move-point",
                                    json!({ "id": id, "point": index, "to": pos }),
                                ),
                                _ => (
                                    "objects.update",
                                    json!({ "id": id, "geometry": geojson::geometry(&shape) }),
                                ),
                            });
                        }
                    }
                    _ => {}
                }
            }
            if resp.clicked_by(Primary)
                && let Some(h) = here
            {
                out.edits
                    .push(select_at(set, &it.hidden, h, tol, dot, mods.command));
            }
        }
        Some(t @ (Tool::Rectangle | Tool::Ellipse | Tool::Line)) => {
            out.double_click_zoom = false;
            if resp.drag_started_by(Primary)
                && let Some(s) = start
            {
                it.drawing = Some(Drawing::Box {
                    tool: t,
                    start: s,
                    end: s,
                });
            }
            if let (Some(Drawing::Box { start, end, .. }), Some(h)) = (&mut it.drawing, here) {
                *end = if mods.shift && t != Tool::Line {
                    // Shift draws a square or circle.
                    let d = (h[0] - start[0]).abs().max((h[1] - start[1]).abs());
                    [
                        start[0] + d * (h[0] - start[0]).signum(),
                        start[1] + d * (h[1] - start[1]).signum(),
                    ]
                } else {
                    h
                };
            }
            if resp.drag_stopped_by(Primary)
                && let Some(Drawing::Box { tool, start, end }) = it.drawing.take()
            {
                let big = (end[0] - start[0]).abs().max((end[1] - start[1]).abs()) * vp.zoom
                    >= MIN_DRAG_PT;
                if big {
                    let (x, y) = (start[0].min(end[0]), start[1].min(end[1]));
                    let (w, h) = ((end[0] - start[0]).abs(), (end[1] - start[1]).abs());
                    let args = match tool {
                        Tool::Rectangle if w > 0.0 && h > 0.0 => {
                            Some(json!({ "rectangle": [x, y, w, h] }))
                        }
                        Tool::Ellipse if w > 0.0 && h > 0.0 => {
                            Some(json!({ "ellipse": [x, y, w, h] }))
                        }
                        Tool::Line => Some(json!({
                            "geometry": { "type": "LineString", "coordinates": [start, end] }
                        })),
                        _ => None,
                    };
                    if let Some(a) = args {
                        // A line is a measurement: it says nothing of the
                        // tissue until someone gives it a class.
                        let a = if tool == Tool::Line {
                            a
                        } else {
                            with_class(a, it)
                        };
                        out.edits.push(("objects.add", a));
                    }
                }
            }
            if resp.clicked_by(Primary)
                && let Some(h) = here
            {
                out.edits
                    .push(select_at(set, &it.hidden, h, tol, dot, mods.command));
            }
        }
        Some(t @ (Tool::Polygon | Tool::Polyline)) => {
            out.double_click_zoom = false;
            let min_step = 2.0 / vp.zoom;
            if resp.drag_started_by(Primary)
                && it.drawing.is_none()
                && let Some(s) = start
            {
                it.drawing = Some(Drawing::Path {
                    tool: t,
                    pts: vec![s],
                    freehand: true,
                    undone: Vec::new(),
                });
            }
            if let (Some(Drawing::Path { pts, freehand, .. }), Some(h)) = (&mut it.drawing, here)
                && *freehand
                && resp.dragged_by(Primary)
            {
                let last = *pts.last().expect("path has a point");
                if ((h[0] - last[0]).powi(2) + (h[1] - last[1]).powi(2)).sqrt() >= min_step {
                    pts.push(h);
                }
            }
            let freehand_done = resp.drag_stopped_by(Primary)
                && matches!(it.drawing, Some(Drawing::Path { freehand: true, .. }));
            // Clicking the first vertex again also closes a polygon.
            let mut closed = false;
            if resp.clicked_by(Primary)
                && let Some(h) = here
            {
                match &mut it.drawing {
                    Some(Drawing::Path {
                        pts,
                        freehand: false,
                        tool: Tool::Polygon,
                        ..
                    }) if pts.len() >= 3
                        && ((h[0] - pts[0][0]).powi(2) + (h[1] - pts[0][1]).powi(2)).sqrt()
                            <= tol =>
                    {
                        closed = true;
                    }
                    Some(Drawing::Path {
                        pts,
                        freehand: false,
                        undone,
                        ..
                    }) => {
                        undone.clear();
                        pts.push(h);
                    }
                    _ => {
                        it.drawing = Some(Drawing::Path {
                            tool: t,
                            pts: vec![h],
                            freehand: false,
                            undone: Vec::new(),
                        })
                    }
                }
            }
            // Enter closes a clicked polygon or ends a polyline, as in
            // QuPath; Backspace takes back the last vertex. Both are taken
            // here so the Enter shortcut (properties) does not also fire.
            let mut enter = false;
            if matches!(
                it.drawing,
                Some(Drawing::Path {
                    freehand: false,
                    ..
                })
            ) && !ctx.egui_wants_keyboard_input()
            {
                let none = egui::Modifiers::NONE;
                enter = ctx.input_mut(|i| i.consume_key(none, egui::Key::Enter));
                if ctx.input_mut(|i| i.consume_key(none, egui::Key::Backspace)) {
                    it.step_corner(false);
                }
            }
            if (freehand_done || closed || enter || resp.double_clicked_by(Primary))
                && let Some(Drawing::Path { tool, pts, .. }) = it.drawing.take()
                && let Some(e) = finish_path(tool, pts, min_step)
            {
                out.edits.push(("objects.add", with_class(e, it)));
            }
        }
        Some(t @ (Tool::Brush | Tool::Wand)) => {
            out.double_click_zoom = false;
            let r = f64::from(it.brush_pt) / vp.zoom;
            let begin = resp.drag_started_by(Primary) || resp.clicked_by(Primary);
            if begin
                && it.drawing.is_none()
                && let Some(s) = start.or(here)
            {
                let erase = mods.alt && !selecting;
                // In selection mode a stroke never edits an annotation.
                let target = set
                    .primary()
                    .filter(|_| !selecting)
                    .filter(|a| a.shape.is_area() && !a.locked)
                    .filter(|a| erase || mods.shift || a.shape.distance_to(s) == 0.0);
                let area = target
                    .and_then(|a| a.shape.to_multi_polygon())
                    .unwrap_or_else(|| MultiPolygon::new(vec![]));
                if !(erase && target.is_none()) {
                    it.drawing = Some(Drawing::Brush {
                        target: target.map(|a| a.id.clone()),
                        area,
                        last: s,
                        erase,
                        wand: t == Tool::Wand,
                    });
                    paint_brush(it, s, r, true, wand);
                }
            }
            if resp.dragged_by(Primary)
                && let Some(h) = here
            {
                paint_brush(it, h, r, false, wand);
            }
            if (resp.drag_stopped_by(Primary) || resp.clicked_by(Primary))
                && let Some(Drawing::Brush { target, area, .. }) = it.drawing.take()
            {
                use geo::Simplify;
                let area = area.simplify(r * 0.02);
                let geometry = geojson::geometry(&Shape::Area(area.clone()));
                match target {
                    Some(id) if area.0.is_empty() => {
                        out.edits.push(("edit.delete", json!({ "ids": [id] })));
                    }
                    Some(id) => out
                        .edits
                        .push(("objects.update", json!({ "id": id, "geometry": geometry }))),
                    None if !area.0.is_empty() => out.edits.push((
                        "objects.add",
                        with_class(json!({ "geometry": geometry }), it),
                    )),
                    None => {}
                }
            }
        }
        Some(Tool::Points) => {
            out.double_click_zoom = false;
            if resp.clicked_by(Primary)
                && let Some(h) = here
            {
                let counting = points_for(set, &it.hidden, it);
                let reach = if finger { FINGER_DOT_PT } else { DOT_PT } / vp.zoom;
                match on_a_dot(set, it, counting, h, reach) {
                    Dot::None => {}
                    Dot::SameClass => {
                        out.said = Some(COUNTED.into());
                        out.pan = true;
                        return out;
                    }
                    // A cell can be positive for two markers, so it counts, but
                    // the new dot hides the one below.
                    Dot::OtherClass(class) => {
                        out.said = Some(format!(
                            "This cell is now counted twice: it was already counted as {class}. Undo takes this one back."
                        ));
                    }
                }
                it.points_class = Some(it.picked_class.clone());
                match counting {
                    Some(a) => {
                        let mut p = a.shape.vertices();
                        p.push(h);
                        out.edits.push((
                                "objects.update",
                                json!({ "id": a.id, "geometry": { "type": "MultiPoint", "coordinates": p } }),
                            ));
                        // Back to an earlier set: the card shows its count.
                        if set.primary().is_none_or(|x| x.id != a.id) {
                            out.edits.push(("objects.select", json!({ "ids": [a.id] })));
                        }
                    }
                    None => out.edits.push((
                        "objects.add",
                        with_class(
                            json!({ "geometry": { "type": "MultiPoint", "coordinates": [h] } }),
                            it,
                        ),
                    )),
                }
            }
            out.pan = true;
        }
    }
    out
}

/// The point set the next point goes into: the selected one, or once another
/// class is picked the last set of that class. `None` starts a new set.
fn points_for<'a>(
    set: &'a Annotations,
    hidden: &Hidden,
    it: &Interaction,
) -> Option<&'a Annotation> {
    let points = |a: &&Annotation| matches!(a.shape, Shape::Points(_)) && !a.locked;
    let now = set.primary().filter(points)?;
    // A set picked by hand goes on whatever its class, until someone says
    // which class to draw with.
    let as_before = it.picked_class.is_none()
        && it
            .points_class
            .as_ref()
            .is_none_or(|c| *c == it.picked_class);
    if now.class == it.picked_class || as_before {
        return Some(now);
    }
    set.all()
        .iter()
        .rev()
        .filter(points)
        .find(|a| a.class == it.picked_class && a.author == now.author && hidden.shows(a))
}

/// A click this near the middle of a placed point, in screen points, is on
/// its dot, which is drawn with a radius of 4.
const DOT_PT: f64 = 5.0;
const FINGER_DOT_PT: f64 = 9.0;
/// How far from a dot a finger picks it or takes hold of it.
const FINGER_PICK_PT: f64 = 16.0;
const COUNTED: &str = "This cell is already counted. To count one right beside it, zoom in first.";

/// What lies under a click that would count a cell.
#[derive(Debug, PartialEq)]
enum Dot {
    None,
    /// A point that counts for the same class already.
    SameClass,
    /// A point of another class, by its name.
    OtherClass(String),
}

/// The point at `p`, placed by the person who is counting: in the set going on,
/// or in another one. One of the same class comes before one of another.
fn on_a_dot(
    set: &Annotations,
    it: &Interaction,
    counting: Option<&Annotation>,
    p: Pt,
    reach: f64,
) -> Dot {
    let (class, by) = match counting {
        Some(a) => (&a.class, a.author.as_deref()),
        None => (&it.picked_class, Some(it.me.as_str())),
    };
    let here = || {
        set.all().iter().filter(|a| {
            matches!(a.shape, Shape::Points(_))
                && a.author.as_deref() == by
                && it.hidden.shows(a)
                && a.shape.distance_to(p) <= reach
        })
    };
    if here().any(|a| a.class == *class) {
        return Dot::SameClass;
    }
    match here().next() {
        Some(a) => Dot::OtherClass(a.class.clone().unwrap_or_else(|| "no class".into())),
        None => Dot::None,
    }
}

fn with_class(mut args: Value, it: &Interaction) -> Value {
    if let Some(c) = &it.picked_class {
        args["class"] = c.clone().into();
    }
    args
}

/// All of `shape` is on the screen.
fn in_view(shape: &Shape, vp: &Viewport, screen: Rect) -> bool {
    let [x0, y0, x1, y1] = shape.bounds();
    let [a, b] = [[x0, y0], [x1, y1]].map(|p| vp.slide_to_screen(Vec2::new(p[0], p[1]), screen));
    a.x >= screen.min.x && a.y >= screen.min.y && b.x <= screen.max.x && b.y <= screen.max.y
}

/// What a drag from `s` takes hold of; none leaves it to move the slide. Any
/// area is held by its outline, and from inside only where `by_inside` says so.
fn begin_move(
    set: &Annotations,
    hidden: &Hidden,
    s: Pt,
    tol: f64,
    dot: f64,
    by_inside: impl Fn(&Annotation) -> bool,
) -> Option<Drawing> {
    // Of a set of points that is selected by itself, the one point there.
    if let Some(a) = set.primary().filter(|a| !a.locked)
        && set.selected_ids().len() == 1
        && let Some((id, index)) = point_at(std::iter::once(a), hidden, s, dot)
    {
        return Some(Drawing::Vertex {
            id: id.to_owned(),
            index,
            pos: s,
        });
    }
    // A vertex of the primary selection first, then any selected shape.
    if let Some(a) = set.primary().filter(|a| !a.locked && hidden.shows(a))
        && let Some(index) = a
            .shape
            .vertices()
            .iter()
            .position(|v| ((v[0] - s[0]).powi(2) + (v[1] - s[1]).powi(2)).sqrt() <= tol)
        && !matches!(a.shape, Shape::Points(_))
    {
        return Some(Drawing::Vertex {
            id: a.id.clone(),
            index,
            pos: s,
        });
    }
    let hit = set.hit_test_where(s, tol, |a| hidden.shows(a))?;
    if !set.is_selected(&hit.id)
        || hit.locked
        || (well_inside(&hit.shape, s, tol) && !by_inside(hit))
    {
        return None;
    }
    let ids = set
        .selected()
        .filter(|a| !a.locked)
        .map(|a| a.id.clone())
        .collect();
    Some(Drawing::Move {
        ids,
        start: s,
        now: s,
    })
}

/// `p` is inside an area, further than `tol` from its outline.
fn well_inside(shape: &Shape, p: Pt, tol: f64) -> bool {
    shape.is_area()
        && (0..8).all(|k| {
            let (y, x) = (f64::from(k) * std::f64::consts::FRAC_PI_4).sin_cos();
            shape.distance_to([p[0] + x * tol, p[1] + y * tol]) == 0.0
        })
}

fn paint_brush(it: &mut Interaction, p: Pt, r: f64, first: bool, grow: &mut WandFn<'_>) {
    let sensitivity = f64::from(it.wand_sensitivity);
    if let Some(Drawing::Brush {
        area,
        last,
        erase,
        wand,
        ..
    }) = &mut it.drawing
    {
        if *wand {
            // The wand grows a region at each sample along the drag; a new
            // sample every fifth of a radius is plenty.
            let moved = ((p[0] - last[0]).powi(2) + (p[1] - last[1]).powi(2)).sqrt();
            if !first && moved < r * 0.2 {
                return;
            }
            if let Some(region) = grow(p, r, sensitivity) {
                *area = if *erase {
                    difference(area, &region)
                } else {
                    union(area, &region)
                };
            }
        } else {
            let seg = brush_segment(*last, p, r);
            *area = if *erase {
                difference(area, &seg)
            } else {
                union(area, &seg)
            };
        }
        *last = p;
    }
}

fn finish_path(tool: Tool, pts: Vec<Pt>, min_step: f64) -> Option<Value> {
    // A double-click adds the same point twice; drop near-duplicates.
    let mut clean: Vec<Pt> = Vec::with_capacity(pts.len());
    for p in pts {
        if clean
            .last()
            .is_none_or(|q: &Pt| ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt() >= min_step)
        {
            clean.push(p);
        }
    }
    match tool {
        Tool::Polygon if clean.len() >= 3 => {
            let mut ring = clean.clone();
            ring.push(clean[0]);
            Some(json!({ "geometry": { "type": "Polygon", "coordinates": [ring] } }))
        }
        Tool::Polyline if clean.len() >= 2 => {
            Some(json!({ "geometry": { "type": "LineString", "coordinates": clean } }))
        }
        _ => None,
    }
}

/// What to draw.
pub struct PaintOptions {
    pub show: bool,
    pub fill: bool,
    pub names: bool,
    /// Labels drawn in place of names, by annotation id, shown even when
    /// names are hidden: the PHI decision sheet's numbers for its marks.
    pub labels: std::collections::HashMap<String, String>,
    /// What is switched off in the layer list.
    pub hidden: Hidden,
    /// The project can only be looked at: no handles to reshape with.
    pub read_only: bool,
    /// Each person's colour, when shapes are coloured by person.
    pub people: Option<std::collections::BTreeMap<String, [u8; 3]>>,
}

/// Who drew `a` on this slide; none for what a catalog layer, slide QC or
/// Trident brought, which is nobody's reading.
pub fn drawn_by(a: &Annotation) -> Option<&str> {
    patina_core::people::whose(a).filter(|_| layer_of(a) == MY_ANNOTATIONS)
}

/// Who drew on this slide, with how many shapes each.
pub fn people_of(set: &Annotations) -> std::collections::BTreeMap<&str, usize> {
    let mut out = std::collections::BTreeMap::new();
    for p in set.all().iter().filter_map(drawn_by) {
        *out.entry(p).or_default() += 1;
    }
    out
}

/// Where two people differ, worked out again only when the shapes change.
#[derive(Default)]
pub struct DifferCache(Option<(u64, Between, Differences)>);

impl DifferCache {
    pub fn of(&mut self, set: &Annotations, between: &Between) -> &Differences {
        let same = |c: &(u64, Between, Differences)| c.0 == set.edits() && c.1 == *between;
        if !self.0.as_ref().is_some_and(same) {
            let d = Differences::of(set.all(), between, drawn_by);
            self.0 = Some((set.edits(), between.clone(), d));
        }
        &self.0.as_ref().expect("just made").2
    }
}

/// Fill what only one of the two outlined, in that person's colour.
pub fn paint_differences(
    painter: &egui::Painter,
    d: &Differences,
    between: &Between,
    opts: &PaintOptions,
    alpha: f32,
    vp: &Viewport,
    screen: Rect,
) {
    let Some(colors) = &opts.people else { return };
    for (who, only) in [
        (&between.first, &d.first_only),
        (&between.second, &d.second_only),
    ] {
        if let Some(c) = colors.get(who) {
            fill(painter, only, with_alpha(*c, alpha), vp, screen);
        }
    }
}

/// Each person's colour, when shapes are coloured by person.
pub fn people_colors(
    set: &Annotations,
    by_person: bool,
) -> Option<std::collections::BTreeMap<String, [u8; 3]>> {
    by_person.then(|| patina_core::people::colors(people_of(set).into_keys()))
}

fn with_alpha(c: [u8; 3], a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], (a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// Draw the annotations and whatever is being drawn.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    painter: &egui::Painter,
    set: &Annotations,
    it: &Interaction,
    tool: Tool,
    vp: &Viewport,
    screen: Rect,
    hover: Option<Pos2>,
    opts: &PaintOptions,
) {
    let vis = vp.visible_slide_rect(screen);
    let (moving, offset): (Vec<String>, Pt) = match &it.drawing {
        Some(Drawing::Move { ids, start, now }) => {
            (ids.clone(), [now[0] - start[0], now[1] - start[1]])
        }
        Some(Drawing::Vertex { id, .. }) => (vec![id.clone()], [0.0, 0.0]),
        Some(Drawing::Brush {
            target: Some(id), ..
        }) => (vec![id.clone()], [0.0, 0.0]),
        _ => (Vec::new(), [0.0, 0.0]),
    };
    if opts.show {
        let mut shown = Vec::new();
        for a in set.all() {
            let b = a.shape.bounds();
            if b[2] < vis.min.x || b[0] > vis.max.x || b[3] < vis.min.y || b[1] > vis.max.y {
                continue;
            }
            if moving.contains(&a.id) || !a.visible {
                continue;
            }
            if !opts.hidden.shows(a) {
                continue;
            }
            draw_annotation(painter, a, set, vp, screen, it.opacity, opts, false);
            shown.push(a);
        }
        // Names after every shape, so a later shape's fill (a pixel
        // classifier's regions, say) never covers an earlier one's name.
        // None covers another: the selected choose their place first, then
        // the biggest. One with nowhere to go waits until you zoom in.
        let size = |a: &Annotation| {
            let b = a.shape.bounds();
            (b[2] - b[0]) * (b[3] - b[1])
        };
        shown.sort_by(|a, b| {
            let picked = |a: &Annotation| set.is_selected(&a.id);
            (picked(b), size(b))
                .partial_cmp(&(picked(a), size(a)))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut taken = Vec::new();
        for a in shown {
            draw_label(painter, a, vp, screen, opts, &mut taken);
        }
    }
    // The point picked by itself, so that it is clear what Delete takes.
    if opts.show
        && it.drawing.is_none()
        && let Some((a, i)) = it.picked_point(set)
        && let Shape::Points(all) = &a.shape
    {
        painter.circle_stroke(
            to_screen(vp, screen, all[i]),
            9.0,
            Stroke::new(3.0, Color32::BLACK),
        );
        painter.circle_stroke(
            to_screen(vp, screen, all[i]),
            9.0,
            Stroke::new(1.5, SELECTED),
        );
    }
    // Live previews.
    let preview = |shape: Shape| {
        let mut a = Annotation::new(String::new(), shape);
        // As it will be added: a line gets no class.
        if tool != Tool::Line {
            a.class = it.picked_class.clone();
        }
        a
    };
    match &it.drawing {
        Some(Drawing::Move { ids, .. }) => {
            for id in ids {
                if let Some(a) = set.get(id) {
                    let mut a = a.clone();
                    a.shape.translate(offset[0], offset[1]);
                    draw_annotation(painter, &a, set, vp, screen, it.opacity, opts, true);
                    draw_label(painter, &a, vp, screen, opts, &mut Vec::new());
                }
            }
        }
        Some(Drawing::Vertex { id, index, pos }) => {
            if let Some(a) = set.get(id) {
                let mut a = a.clone();
                a.shape.move_vertex(*index, *pos);
                draw_annotation(painter, &a, set, vp, screen, it.opacity, opts, true);
                draw_label(painter, &a, vp, screen, opts, &mut Vec::new());
            }
        }
        Some(Drawing::Box { tool, start, end }) => {
            let s = match tool {
                Tool::Rectangle => Shape::rect_from_corners(*start, *end),
                Tool::Ellipse => Shape::ellipse_from_corners(*start, *end),
                _ => Shape::Line { a: *start, b: *end },
            };
            draw_annotation(
                painter,
                &preview(s),
                set,
                vp,
                screen,
                it.opacity,
                opts,
                true,
            );
        }
        Some(Drawing::Path {
            tool,
            pts,
            freehand,
            ..
        }) => {
            let mut pts = pts.clone();
            let first = pts.first().copied().filter(|_| !freehand);
            if !freehand && let Some(h) = hover {
                pts.push(to_slide(vp, screen, h));
            }
            if pts.len() >= 2 {
                let s = if *tool == Tool::Polygon && pts.len() >= 3 {
                    Shape::polygon(&pts)
                } else {
                    Shape::Polyline(pts)
                };
                draw_annotation(
                    painter,
                    &preview(s),
                    set,
                    vp,
                    screen,
                    it.opacity,
                    opts,
                    true,
                );
            }
            // One corner makes no line yet, and a finger leaves no pointer to
            // draw one to.
            if let Some(p) = first {
                let at = to_screen(vp, screen, p);
                painter.circle_filled(at, 6.0, Color32::BLACK);
                painter.circle_filled(at, 4.5, Color32::WHITE);
            }
        }
        Some(Drawing::Brush { target, area, .. }) => {
            let mut a = target
                .as_ref()
                .and_then(|id| set.get(id).cloned())
                .unwrap_or_else(|| preview(Shape::Points(vec![])));
            a.shape = Shape::Area(area.clone());
            draw_annotation(painter, &a, set, vp, screen, it.opacity, opts, true);
        }
        None => {}
    }
    // The brush outline follows the pointer.
    if matches!(tool, Tool::Brush | Tool::Wand)
        && let Some(h) = hover.filter(|h| to_erect(screen).contains(*h))
    {
        painter.circle_stroke(
            h,
            it.brush_pt,
            Stroke::new(1.0, Color32::from_white_alpha(200)),
        );
    }
}

fn to_erect(r: Rect) -> ERect {
    ERect::from_min_max(
        Pos2::new(r.min.x as f32, r.min.y as f32),
        Pos2::new(r.max.x as f32, r.max.y as f32),
    )
}

/// Paint an outline or a line, without spikes at its sharp corners.
pub(crate) fn outline(painter: &egui::Painter, pts: &[Pos2], closed: bool, stroke: Stroke) {
    let (runs, whole) = runs(pts, closed);
    for run in runs {
        painter.add(if let [speck] = run[..] {
            egui::Shape::circle_filled(speck, stroke.width / 2.0, stroke.color)
        } else if whole {
            egui::Shape::closed_line(run, stroke)
        } else {
            egui::Shape::line(run, stroke)
        });
    }
}

/// The outline cut where it turns back on itself, since the painter carries
/// the edges of such a corner on to where they meet, far across the scan.
/// Points that fall together at this zoom are taken as one: between them the
/// line turns back too. A closed outline with no such corner is one run, to be
/// closed, and the answer says so.
fn runs(pts: &[Pos2], closed: bool) -> (Vec<Vec<Pos2>>, bool) {
    let mut pts = pts.to_vec();
    pts.dedup_by(|a, b| a.distance(*b) < 0.1);
    // A ring may come with its first point again at the end.
    while closed && pts.len() > 1 && pts[0].distance(pts[pts.len() - 1]) < 0.1 {
        pts.pop();
    }
    let n = pts.len();
    if n == 0 {
        return (Vec::new(), false);
    }
    let sharp = |a: Pos2, b: Pos2, c: Pos2| (b - a).normalized().dot((c - b).normalized()) < -0.5;
    if closed {
        let Some(first) = (0..n).find(|&i| sharp(pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]))
        else {
            return (vec![pts], true);
        };
        // Start and end there.
        pts.rotate_left(first);
        pts.push(pts[0]);
    }
    let mut out = vec![vec![pts[0]]];
    for i in 1..pts.len() {
        let run = out.last_mut().expect("one run at least");
        run.push(pts[i]);
        if i + 1 < pts.len() && sharp(pts[i - 1], pts[i], pts[i + 1]) {
            out.push(vec![pts[i]]);
        }
    }
    (out, false)
}

#[allow(clippy::too_many_arguments)]
fn draw_annotation(
    painter: &egui::Painter,
    a: &Annotation,
    set: &Annotations,
    vp: &Viewport,
    screen: Rect,
    opacity: f32,
    opts: &PaintOptions,
    active: bool,
) {
    let selected = active || set.is_selected(&a.id);
    let person = opts.people.as_ref().and_then(|c| c.get(drawn_by(a)?));
    let color = person
        .copied()
        .unwrap_or_else(|| a.display_color(set.classes()));
    let stroke_col = if selected {
        SELECTED.gamma_multiply(opacity)
    } else {
        with_alpha(color, opacity)
    };
    let stroke = Stroke::new(if selected { 2.5 } else { 1.5 }, stroke_col);
    let map = |p: &Pt| to_screen(vp, screen, *p);
    // Grey is faint on a stained section: a dark edge carries it there.
    let faint = !selected && color == patina_core::annotation::NO_CLASS_COLOR;
    let edge = Stroke::new(
        stroke.width + 2.0,
        Color32::from_black_alpha(190).gamma_multiply(opacity),
    );
    match &a.shape {
        Shape::Line { a: p, b } => {
            if faint {
                painter.line_segment([map(p), map(b)], edge);
            }
            painter.line_segment([map(p), map(b)], stroke);
        }
        Shape::Polyline(p) => {
            let pts: Vec<Pos2> = p.iter().map(map).collect();
            if faint {
                outline(painter, &pts, false, edge);
            }
            outline(painter, &pts, false, stroke);
        }
        Shape::Points(p) => {
            for q in p {
                painter.circle(
                    map(q),
                    4.0,
                    with_alpha(color, opacity),
                    Stroke::new(1.0, if selected { SELECTED } else { Color32::BLACK }),
                );
            }
        }
        shape => {
            let Some(mp) = shape.to_multi_polygon() else {
                return;
            };
            if opts.fill {
                fill(painter, &mp, with_alpha(color, 0.25 * opacity), vp, screen);
            }
            for poly in mp.iter() {
                for ring in std::iter::once(poly.exterior()).chain(poly.interiors()) {
                    let pts: Vec<Pos2> = ring.0.iter().map(|c| map(&[c.x, c.y])).collect();
                    // Drafts nobody has approved are dashed.
                    if a.extra.contains_key(patina_core::pixel_classifier::DRAFT) {
                        let bold = Stroke::new(stroke.width + 1.0, stroke.color);
                        painter.extend(egui::Shape::dashed_line(&pts, bold, 8.0, 5.0));
                    } else {
                        if faint {
                            outline(painter, &pts, true, edge);
                        }
                        outline(painter, &pts, true, stroke);
                    }
                }
            }
        }
    }
    if selected && !a.locked && !opts.read_only && set.primary().is_some_and(|p| p.id == a.id) {
        for v in a.shape.vertices() {
            if matches!(a.shape, Shape::Points(_)) {
                break;
            }
            painter.rect_filled(
                ERect::from_center_size(map(&v), egui::vec2(5.0, 5.0)),
                0.0,
                SELECTED,
            );
        }
    }
}

/// The smallest a shape can be on screen, in points across its longer
/// side, for its name to show: below this the shape is a speck at this
/// zoom and its name would only pile up on its neighbours' (N25).
pub const MIN_NAMED_SIZE: f32 = 40.0;

/// Whether a shape is big enough on screen to carry its name. A single
/// point always is; its name is all there is to see of it.
fn big_enough_for_name(a: &Annotation, vp: &Viewport, screen: Rect) -> bool {
    if let Shape::Points(p) = &a.shape
        && p.len() <= 1
    {
        return true;
    }
    let b = a.shape.bounds();
    let (p, q) = (
        to_screen(vp, screen, [b[0], b[1]]),
        to_screen(vp, screen, [b[2], b[3]]),
    );
    (q.x - p.x).abs().max((q.y - p.y).abs()) >= MIN_NAMED_SIZE
}

/// Draw an annotation's name, or its decision-sheet label, on a dark box
/// at its centre; above or below it where one of the boxes in `taken` is in
/// the way. A name with no free place is left out, a label never is.
fn draw_label(
    painter: &egui::Painter,
    a: &Annotation,
    vp: &Viewport,
    screen: Rect,
    opts: &PaintOptions,
    taken: &mut Vec<ERect>,
) {
    let map = |p: &Pt| to_screen(vp, screen, *p);
    let label = opts
        .labels
        .get(&a.id)
        .or(if opts.names { a.name.as_ref() } else { None });
    // Decision-sheet numbers always show; names only on shapes big
    // enough to read them beside.
    let label =
        label.filter(|_| opts.labels.contains_key(&a.id) || big_enough_for_name(a, vp, screen));
    if let Some(n) = label {
        // On a dark label, kept inside the canvas so names of shapes at
        // the edge stay readable; long names are cut short.
        let b = a.shape.bounds();
        let c = map(&[(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0]);
        let text: String = if n.chars().count() > 40 {
            n.chars().take(39).chain(['…']).collect()
        } else {
            n.clone()
        };
        let galley = painter.layout_no_wrap(text, egui::FontId::proportional(13.0), Color32::WHITE);
        let pad = egui::vec2(6.0, 3.0);
        let size = galley.size() + 2.0 * pad;
        let bounds = painter.clip_rect().shrink(4.0);
        let shape_rect = ERect::from_two_pos(map(&[b[0], b[1]]), map(&[b[2], b[3]]));
        if !shape_rect.intersects(painter.clip_rect()) {
            return;
        }
        let inside = |r: ERect| {
            if bounds.width() <= size.x || bounds.height() <= size.y {
                return r;
            }
            r.translate(egui::vec2(
                (bounds.left() - r.left()).max(0.0) + (bounds.right() - r.right()).min(0.0),
                (bounds.top() - r.top()).max(0.0) + (bounds.bottom() - r.bottom()).min(0.0),
            ))
        };
        let beside = size.y / 2.0 + 3.0;
        let places = [
            c,
            Pos2::new(c.x, shape_rect.top() - beside),
            Pos2::new(c.x, shape_rect.bottom() + beside),
        ]
        .map(|at| inside(ERect::from_center_size(at, size)));
        let free = |r: &ERect| !taken.iter().any(|t| t.intersects(*r));
        let r = match places.into_iter().find(free) {
            Some(r) => r,
            None if opts.labels.contains_key(&a.id) => places[0],
            None => return,
        };
        taken.push(r);
        painter.rect_filled(r, 4.0, Color32::from_black_alpha(170));
        painter.galley(r.min + pad, galley, Color32::WHITE);
    }
}

fn fill(
    painter: &egui::Painter,
    mp: &MultiPolygon<f64>,
    color: Color32,
    vp: &Viewport,
    screen: Rect,
) {
    let mut mesh = egui::Mesh::default();
    for poly in mp.iter() {
        let tri = poly.earcut_triangulation();
        let base = mesh.vertices.len() as u32;
        for c in &tri.vertices {
            mesh.colored_vertex(to_screen(vp, screen, *c), color);
        }
        for t in tri.triangle_indices.as_chunks::<3>().0 {
            mesh.add_triangle(base + t[0] as u32, base + t[1] as u32, base + t[2] as u32);
        }
    }
    painter.add(mesh);
}

/// The toolbar under the menu bar: tools, then annotation display toggles
/// and overlay opacity, as in QuPath's toolbar. Returns commands to run.
pub fn toolbar(
    ui: &mut egui::Ui,
    tool: Tool,
    selecting: bool,
    it: &mut Interaction,
    has_slide: bool,
    classes: &[PathClass],
    picker: bool,
) -> Vec<Edit> {
    let mut run = Vec::new();
    // Short of room (a laptop-width window, the Mac title bar with the mode
    // switcher beside it), the labelled toggles drop their words and keep
    // their icons and tooltips. The full width is remembered from the
    // last frame that had room, per tool kind (Brush and Wand add sliders).
    let sliders = matches!(tool, Tool::Brush | Tool::Wand);
    let (full_id, compact_id) = toolbar_width_ids(sliders);
    let full: Option<f32> = ui.data(|d| d.get_temp(full_id));
    let compact = full.is_some_and(|w| w > ui.available_width() + 0.5);
    let row = ui.horizontal(|ui| {
        ui.add_enabled_ui(has_slide, |ui| {
            use crate::icons as ic;
            let labelled = |ui: &egui::Ui, icon: &str, label: &str| -> egui::WidgetText {
                if compact {
                    ic::icon(icon).size(17.0).into()
                } else {
                    ic::with_label(ui, icon, label)
                }
            };
            // Icon buttons with the name and key on hover, as in QuPath and
            // Rerun; screen readers (and tests) get the plain name.
            let toggle = |ui: &mut egui::Ui, on: bool, text: egui::WidgetText, name: &str, tip: &str| {
                let r = ui.selectable_label(on, text).on_hover_text(tip);
                let name = name.to_owned();
                r.widget_info(|| {
                    egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, on, &name)
                });
                r.clicked()
            };
            for (t, icon, label, key) in [
                (Tool::Move, ic::HAND, "Move", "M"),
                (Tool::Rectangle, ic::RECTANGLE, "Rectangle", "R"),
                (Tool::Ellipse, ic::CIRCLE, "Ellipse", "O"),
                (Tool::Line, ic::LINE_SEGMENT, "Line", "L"),
                (Tool::Polygon, ic::POLYGON, "Polygon", "P"),
                (Tool::Polyline, ic::PATH, "Polyline", "V"),
                (Tool::Brush, ic::PAINT_BRUSH, "Brush", "B"),
                (Tool::Wand, ic::MAGIC_WAND, "Wand", "W"),
                (Tool::Points, ic::MAP_PIN, "Points", "."),
            ] {
                let tip = format!("{label} tool ({key})");
                if toggle(ui, tool == t, ic::icon(icon).size(17.0).into(), label, &tip) {
                    run.push((t.command_id(), json!({})));
                }
            }
            if toggle(
                ui,
                selecting,
                labelled(ui, ic::SELECTION, "Select"),
                "Select",
                "Selection mode (S): the drawing tools select annotations inside the shape instead of drawing",
            ) {
                run.push(("tools.selection-mode", json!({})));
            }
            if picker {
                ui.separator();
                class_picker(ui, it, classes, compact, &mut run);
            }
            if matches!(tool, Tool::Brush | Tool::Wand) {
                ui.separator();
                ui.add(
                    egui::Slider::new(&mut it.brush_pt, 2.0..=150.0)
                        .logarithmic(true)
                        .text(if tool == Tool::Wand { "Wand" } else { "Brush" }),
                )
                .on_hover_text("Radius in screen points; hold Alt to erase");
            }
            if tool == Tool::Wand {
                ui.add(
                    egui::Slider::new(&mut it.wand_sensitivity, 0.5..=5.0)
                        .text("Sensitivity"),
                )
                .on_hover_text("How far colours may differ from the clicked one; lower is tighter");
            }
        });
    });
    let w = row.response.rect.width();
    ui.data_mut(|d| d.insert_temp(if compact { compact_id } else { full_id }, w));
    run
}

/// How the annotations are drawn: shown, filled, named, and how opaque.
pub fn look_row(ui: &mut egui::Ui, it: &mut Interaction, on: [bool; 3], run: &mut Vec<Edit>) {
    use crate::icons as ic;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (on, icon, label, id, tip) in [
            (
                on[0],
                ic::EYE,
                "Show",
                "view.annotations",
                "Show annotations",
            ),
            (
                on[1],
                ic::PAINT_BUCKET,
                "Fill",
                "view.fill-annotations",
                "Fill annotations (F)",
            ),
            (
                on[2],
                ic::TEXT_AA,
                "Names",
                "view.annotation-names",
                "Show names (N)",
            ),
        ] {
            let r = ui
                .selectable_label(on, ic::with_label(ui, icon, label))
                .on_hover_text(tip);
            r.widget_info(|| {
                egui::WidgetInfo::selected(egui::accesskit::Role::Button, true, on, label)
            });
            if r.clicked() {
                run.push((id, json!({})));
            }
        }
        ui.spacing_mut().slider_width = (ui.available_width() - 6.0).max(40.0);
        let r = ui
            .add(egui::Slider::new(&mut it.opacity, 0.0..=1.0).show_value(false))
            .on_hover_text("Opacity of the annotations");
        r.widget_info(|| egui::WidgetInfo::slider(true, f64::from(it.opacity), "Opacity"));
    });
}

fn toolbar_width_ids(sliders: bool) -> (egui::Id, egui::Id) {
    (
        egui::Id::unique(("annotation-toolbar-full", sliders)),
        egui::Id::unique(("annotation-toolbar-compact", sliders)),
    )
}

/// Pick the class to draw with from the keyboard, whether or not the
/// drawing tools are on screen.
pub fn class_keys(ctx: &egui::Context, it: &mut Interaction, classes: &[PathClass]) {
    if ctx.egui_wants_keyboard_input() {
        return;
    }
    match ctx.input(|i| class_shortcut(&i.events)) {
        None => {}
        Some(0) => it.picked_class = None,
        Some(k) => {
            if let Some(c) = classes.get(k - 1) {
                it.picked_class = Some(c.name.clone());
            }
        }
    }
}

/// Shift plus a digit picks the class to draw with: Shift+1 the first
/// class in the list, Shift+0 none. Plain digits belong to the channels and
/// Alt digits to review marks. Read from the physical key, since Shift+1
/// types "!" on most keyboards.
fn class_shortcut(events: &[egui::Event]) -> Option<usize> {
    use egui::Key::*;
    events.iter().rev().find_map(|e| match e {
        egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat: false,
            modifiers,
        } if modifiers.shift && !modifiers.command && !modifiers.alt && !modifiers.ctrl => {
            [Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9]
                .iter()
                .position(|d| physical_key.unwrap_or(*key) == *d)
        }
        _ => None,
    })
}

/// The class new shapes get, picked from the toolbar: the drawing palette,
/// with Shift+digit shortcuts, and a field to add a class.
fn class_picker(
    ui: &mut egui::Ui,
    it: &mut Interaction,
    classes: &[PathClass],
    compact: bool,
    run: &mut Vec<Edit>,
) {
    let picked = it
        .picked_class
        .as_deref()
        .and_then(|p| classes.iter().find(|c| c.name == p));
    if let Some(c) = picked {
        swatch(ui, c.color);
    }
    // Short of room, just the class's name (or "Class"); screen readers
    // still hear the whole "Class: …".
    let full = match &it.picked_class {
        Some(c) => format!("Class: {c}"),
        None => "Class: none".to_owned(),
    };
    let label = match (&it.picked_class, compact) {
        (_, false) => full.clone(),
        (Some(c), true) => c.clone(),
        (None, true) => "Class".to_owned(),
    };
    ui.menu_button(crate::icons::with_caret(ui, &label), |ui| {
        ui.label(egui::RichText::new("New shapes get").small().weak());
        for (i, c) in classes.iter().enumerate() {
            ui.horizontal(|ui| {
                swatch(ui, c.color);
                let on = it.picked_class.as_deref() == Some(c.name.as_str());
                if ui.selectable_label(on, &c.name).clicked() {
                    it.picked_class = Some(c.name.clone());
                    ui.close();
                }
                if i < 9 {
                    ui.weak(format!("Shift+{}", i + 1));
                }
            });
        }
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            if ui
                .selectable_label(it.picked_class.is_none(), "No class")
                .clicked()
            {
                it.picked_class = None;
                ui.close();
            }
            ui.weak("Shift+0");
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut it.new_class)
                    .hint_text("New class")
                    .desired_width(120.0),
            )
            .accessible_name("New class");
            let name = it.new_class.trim().to_owned();
            if ui
                .add_enabled(
                    !name.is_empty() && !classes.iter().any(|c| c.name == name),
                    egui::Button::new("Add"),
                )
                .clicked()
            {
                let color = class_color(classes.len());
                run.push(("objects.add-class", json!({ "name": name, "color": color })));
                it.picked_class = Some(name);
                it.new_class.clear();
            }
        });
    })
    .response
    .on_hover_text("The class new shapes get (Shift+1 to 9; Shift+0 for none)")
    .widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &full));
}

/// `n` with thousands separators: 443,514.
pub(crate) fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn swatch(ui: &mut egui::Ui, c: [u8; 3]) {
    let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(12.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(r, 2.0, Color32::from_rgb(c[0], c[1], c[2]));
}

/// Label for an annotation in lists.
pub fn display_name(a: &Annotation) -> String {
    let base = a.name.clone().unwrap_or_else(|| shape_name(a));
    match &a.class {
        Some(c) => format!("{base} ({c})"),
        None => base,
    }
}

/// What the layer list shows and switches: the viewer's hidden layers and
/// detection filter, and the slide's detections summed up by source.
pub struct LayerList<'a> {
    /// Slide QC's outlines are on.
    pub qc_shown: bool,
    pub hidden: &'a mut std::collections::HashSet<patina_api::Layer>,
    pub filter: &'a mut crate::analysis::DetectionFilter,
    /// Annotations coloured by person, and whose are hidden.
    pub people: &'a mut patina_core::people::PeopleView,
    /// How the two compared differ.
    pub differ: Option<String>,
    /// The detections by source, each with its classes.
    pub detections: Vec<crate::analysis::DetLayer>,
    /// The detections carry measurements (marker intensities, say), so they
    /// can be classified with gates.
    pub has_measurements: bool,
    /// The open slide has marker channels (multiplex/fluorescence), so the
    /// gating panel applies.
    pub multiplex: bool,
    /// The record of the layer whose details are open, if any.
    pub info: Option<Value>,
    /// The patches of an open Trident folder.
    pub patches: Option<PatchCard>,
    /// What the cells are coloured by, and could be.
    pub coloring: crate::genes::Coloring,
    /// Single transcripts, where they can be shown.
    pub transcripts: Option<crate::genes::PointCard>,
}

/// What the layer list says of Trident's patches on the slide.
pub struct PatchCard {
    pub on: bool,
    pub count: usize,
    pub color: [u8; 3],
    pub note: String,
    /// The outlines were changed after they were made.
    pub outdated: bool,
}

/// The layer key of annotations drawn on the slide (as opposed to ones a
/// catalog layer brought), in the hidden-layers set.
pub const MY_ANNOTATIONS: &str = "patina:my-annotations";

/// The layer key of what slide QC outlined.
pub const QC_OUTLINES: &str = "patina:slide-qc";

/// The layer key of the tissue outlines that came from a Trident folder.
pub const TRIDENT_OUTLINES: &str = "patina:trident";

/// What marks such an outline, with the settings it was found with.
pub const TRIDENT_KEY: &str = "trident";

/// The layer an annotation belongs to: a catalog layer's tag,
/// [`QC_OUTLINES`], [`TRIDENT_OUTLINES`] or [`MY_ANNOTATIONS`].
pub fn layer_of(a: &Annotation) -> &str {
    match catalog_layer(a) {
        Some(tag) => tag,
        None if a.extra.contains_key(TRIDENT_KEY) => TRIDENT_OUTLINES,
        None if crate::blackout::from_qc(a) => QC_OUTLINES,
        None => MY_ANNOTATIONS,
    }
}

/// The catalog layer an annotation came with, if any.
pub fn catalog_layer(a: &Annotation) -> Option<&str> {
    a.extra.get("catalogLayer").and_then(|v| v.as_str())
}

/// What an unclassified row is called: cells without a class, or
/// shapes with no class.
fn class_label(name: &str, detections: bool) -> &str {
    match (name.is_empty(), detections) {
        (false, _) if name == crate::blackout::IGNORED_CLASS => "Too small to measure",
        (false, _) => name,
        (true, true) => "Unclassified",
        (true, false) => "No class",
    }
}

/// An eye that shows whether something is drawn; true when clicked.
pub(crate) fn eye(ui: &mut egui::Ui, on: bool, what: &str) -> bool {
    let code = if on {
        crate::icons::EYE
    } else {
        crate::icons::EYE_SLASH
    };
    let text = crate::icons::icon(code).size(14.0);
    let text = if on { text } else { text.weak() };
    let tip = if on {
        format!("Hide {what}")
    } else {
        format!("Show {what}")
    };
    let r = ui
        .add(
            egui::Button::new(text)
                .frame(false)
                .min_size(egui::vec2(18.0, 18.0)),
        )
        .on_hover_text(&tip)
        .accessible_name(tip);
    let clicked = r.clicked();
    if clicked {
        r.surrender_focus();
    }
    clicked
}

fn flip<T: Ord + Clone>(set: &mut std::collections::BTreeSet<T>, v: &T) {
    if !set.remove(v) {
        set.insert(v.clone());
    }
}

/// A layer card: a tinted box holding one layer's header and legend.
fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;
            add(ui)
        })
        .inner
}

/// A card's top line: an eye, the layer's name (wrapped, never cut short)
/// and its count on the right. True when the eye was clicked.
fn card_header(
    ui: &mut egui::Ui,
    on: bool,
    title: &str,
    count: &str,
    it: &mut Interaction,
    id: &str,
) -> bool {
    let mut clicked = false;
    ui.horizontal_top(|ui| {
        clicked = eye(ui, on, title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            let open = it.info_layer.as_deref() == Some(id);
            let r = ui
                .add(
                    egui::Button::new(crate::icons::icon(crate::icons::INFO).size(14.0))
                        .frame(false)
                        .selected(open),
                )
                .on_hover_text("About this layer: who made it, how, licence and citation");
            let name = format!("About {title}");
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
            if r.clicked() {
                it.info_layer = if open { None } else { Some(id.to_owned()) };
            }
            ui.weak(count);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(title).strong()).wrap());
            });
        });
    });
    clicked
}

/// A line of small grey text under a card's header.
fn card_note(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).small().weak()).wrap());
}

/// One legend row: eye (switches the class everywhere), swatch, name,
/// count. Returns true when the eye was clicked.
/// `hint` is what the class means, on hover; empty for nothing to say.
fn legend_row(
    ui: &mut egui::Ui,
    shown: bool,
    color: [u8; 3],
    label: &str,
    n: usize,
    hint: &str,
) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        clicked = eye(ui, shown, label);
        swatch(ui, color);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.weak(thousands(n)).on_hover_text("How many on the slide");
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let r = ui.add(egui::Label::new(label).truncate());
                if !hint.is_empty() {
                    r.on_hover_text(hint);
                }
            });
        });
    });
    clicked
}

/// A card for one source of detections: what it is, its classes, and how
/// the cells are drawn.
fn detection_card(
    ui: &mut egui::Ui,
    d: &crate::analysis::DetLayer,
    layers: &mut LayerList,
    it: &mut Interaction,
    run: &mut Vec<Edit>,
) {
    use patina_api::Layer;
    let all_on = !layers.hidden.contains(&Layer::Detections);
    let on = all_on && !layers.filter.hidden_sources.contains(&d.tag);
    card(ui, |ui| {
        let id = if d.tag.is_empty() {
            crate::layer_info::OTHER_DETECTIONS
        } else {
            d.tag.as_str()
        };
        if card_header(ui, on, &d.title, &thousands(d.count), it, id) {
            if on {
                layers.filter.hidden_sources.insert(d.tag.clone());
            } else {
                layers.hidden.remove(&Layer::Detections);
                layers.filter.hidden_sources.remove(&d.tag);
            }
        }
        let classified = d.classes.iter().any(|c| !c.0.is_empty());
        let what = match (d.tiles, classified) {
            (true, _) => "tiles",
            (false, true) => "cells, classified",
            (false, false) => "cells",
        };
        let line = if d.maker.is_empty() {
            format!("{} {what}", thousands(d.count))
        } else {
            format!("{} · {} {what}", d.maker, thousands(d.count))
        };
        card_note(ui, &line);
        crate::genes::color_row(ui, &layers.coloring, run);
        let measured = layers.coloring.by.is_some();
        let every = patina_core::labels::card(&d.tag, patina_core::labels::EVERY)
            .map(|c| c.lines().join("\n"))
            .unwrap_or_default();
        for (class, color, n) in &d.classes {
            let shown = !layers.filter.hidden_classes.contains(class);
            let hint = if class.is_empty() { &every } else { "" };
            // The class is not what the colours on the slide show.
            let color = if measured {
                crate::analysis::UNTYPED_COLOR
            } else {
                *color
            };
            if legend_row(ui, shown, color, class_label(class, true), *n, hint) {
                flip(&mut layers.filter.hidden_classes, class);
            }
        }
        let untyped = d.classes.iter().any(|c| c.0.is_empty());
        let offer = untyped
            && !d.tiles
            && layers.has_measurements
            && layers.multiplex
            && layers.hidden.contains(&Layer::GatingPanel);
        if offer
            && ui
                .button("Classify cells by markers…")
                .on_hover_text(
                    "Open the gating panel: set a threshold per marker and name the cell types",
                )
                .clicked()
        {
            layers.hidden.remove(&Layer::GatingPanel);
        }
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Draw as").small().weak());
            let fill = !layers.hidden.contains(&Layer::DetectionFill);
            if ui.selectable_label(!fill, "Outline").clicked() && fill {
                layers.hidden.insert(Layer::DetectionFill);
            }
            if ui.selectable_label(fill, "Fill").clicked() && !fill {
                layers.hidden.remove(&Layer::DetectionFill);
            }
        });
    });
}

/// The reading indicator or offer card for the Xenium or Visium HD run that
/// the image is of.
fn xenium_card(ui: &mut egui::Ui, layers: &LayerList, run: &mut Vec<Edit>) {
    if let Some(reading) = &layers.coloring.reading {
        card(ui, |ui| {
            ui.strong(reading.title);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak(reading.note);
            });
        });
        return;
    }
    let Some(offer) = &layers.coloring.offer else {
        return;
    };
    card(ui, |ui| {
        ui.strong(offer.title);
        card_note(ui, offer.note);
        if ui.button("Add its cells and genes").clicked() {
            run.push((offer.command, offer.args.clone()));
        }
    });
}

/// The genes whose single transcripts are shown as points.
fn transcript_card(ui: &mut egui::Ui, layers: &LayerList, run: &mut Vec<Edit>) {
    let (Some(points), Some(genes)) = (&layers.transcripts, &layers.coloring.genes) else {
        return;
    };
    card(ui, |ui| {
        ui.strong("Transcripts");
        card_note(ui, "Each point is one transcript, where Xenium found it.");
        crate::genes::point_rows(ui, points, genes, run);
    });
}

/// Classes of `shapes` with their colours and counts, most common first,
/// unclassified last. Points that were counted are counted here too, not
/// the sets they are in.
pub(crate) fn annotation_legend<'a>(
    set: &Annotations,
    shapes: impl Iterator<Item = &'a Annotation>,
) -> Vec<(String, [u8; 3], usize)> {
    let mut m: std::collections::BTreeMap<String, ([u8; 3], usize)> = Default::default();
    for a in shapes {
        let e = m
            .entry(a.class.clone().unwrap_or_default())
            .or_insert((a.display_color(set.classes()), 0));
        e.1 += match &a.shape {
            Shape::Points(p) => p.len(),
            _ => 1,
        };
    }
    let mut v: Vec<_> = m.into_iter().map(|(c, (col, n))| (c, col, n)).collect();
    v.sort_by_key(|(c, _, n)| (c.is_empty(), std::cmp::Reverse(*n)));
    v
}

/// A card for annotations a catalog layer brought (CAMELYON16 contours,
/// say): who made them, and their classes.
fn catalog_card(
    ui: &mut egui::Ui,
    set: &Annotations,
    tag: &str,
    layers: &mut LayerList,
    it: &mut Interaction,
) {
    let shapes: Vec<&Annotation> = set
        .all()
        .iter()
        .filter(|a| catalog_layer(a) == Some(tag))
        .collect();
    let first = shapes[0];
    // The catalog writes "<layer> from <dataset> <version> (<licence>), slide …".
    let title = first
        .description
        .as_deref()
        .and_then(|d| d.split(" from ").next())
        .filter(|t| !t.is_empty())
        .unwrap_or(tag)
        .to_owned();
    let all_on = !layers.hidden.contains(&patina_api::Layer::Annotations);
    let on = all_on && !layers.filter.hidden_sources.contains(tag);
    card(ui, |ui| {
        if card_header(ui, on, &title, &thousands(shapes.len()), it, tag) {
            if on {
                layers.filter.hidden_sources.insert(tag.to_owned());
            } else {
                layers.hidden.remove(&patina_api::Layer::Annotations);
                layers.filter.hidden_sources.remove(tag);
            }
        }
        let maker = first.author.as_deref().unwrap_or("Data catalog");
        card_note(
            ui,
            &format!("{maker} · {} shapes, locked", thousands(shapes.len())),
        );
        if let Some(d) = &first.description {
            ui.label(egui::RichText::new(d).small()).on_hover_text(tag);
        }
        let hints = crate::layer_info::class_hints(shapes.iter().copied(), tag);
        for (class, color, n) in annotation_legend(set, shapes.iter().copied()) {
            let shown = !layers.filter.hidden_classes.contains(&class);
            let hint = hints.get(&class).map_or("", String::as_str);
            if legend_row(ui, shown, color, class_label(&class, false), n, hint) {
                flip(&mut layers.filter.hidden_classes, &class);
            }
        }
    });
}

/// The card for what slide QC outlined: a computer's work, so apart from
/// the shapes people drew.
fn qc_card(
    ui: &mut egui::Ui,
    set: &Annotations,
    layers: &mut LayerList,
    it: &mut Interaction,
    run: &mut Vec<Edit>,
) {
    let shapes = || set.all().iter().filter(|a| layer_of(a) == QC_OUTLINES);
    let count = shapes().count();
    if count == 0 {
        return;
    }
    let all_on = !layers.hidden.contains(&patina_api::Layer::Annotations);
    let on = all_on && layers.qc_shown;
    card(ui, |ui| {
        if card_header(ui, on, "Slide QC", &thousands(count), it, QC_OUTLINES) {
            if !on {
                layers.hidden.remove(&patina_api::Layer::Annotations);
            }
            run.push(("view.qc-outlines", json!({ "on": !on })));
        }
        card_note(ui, "Outlined by Patina's automatic check, not by a person.");
        for (class, color, n) in annotation_legend(set, shapes()) {
            let shown = !layers.filter.hidden_classes.contains(&class);
            if legend_row(ui, shown, color, class_label(&class, false), n, "") {
                flip(&mut layers.filter.hidden_classes, &class);
            }
        }
    });
}

/// The cards for what came from a Trident folder: the tissue outlines, which
/// are annotations, and the patches, which are only drawn.
fn trident_cards(
    ui: &mut egui::Ui,
    set: &Annotations,
    layers: &mut LayerList,
    it: &mut Interaction,
    run: &mut Vec<Edit>,
) {
    let shapes = || set.all().iter().filter(|a| layer_of(a) == TRIDENT_OUTLINES);
    let count = shapes().count();
    if count > 0 {
        let all_on = !layers.hidden.contains(&patina_api::Layer::Annotations);
        let on = all_on && !layers.filter.hidden_sources.contains(TRIDENT_OUTLINES);
        card(ui, |ui| {
            let title = "Trident's tissue outlines";
            if card_header(ui, on, title, &thousands(count), it, TRIDENT_OUTLINES) {
                if on {
                    let hidden = &mut layers.filter.hidden_sources;
                    hidden.insert(TRIDENT_OUTLINES.to_owned());
                } else {
                    layers.hidden.remove(&patina_api::Layer::Annotations);
                    layers.filter.hidden_sources.remove(TRIDENT_OUTLINES);
                }
            }
            card_note(
                ui,
                "Found by a computer, and possibly corrected since. Correct them with the drawing \
                 tools, then save them for Trident.",
            );
            for (class, color, n) in annotation_legend(set, shapes()) {
                let shown = !layers.filter.hidden_classes.contains(&class);
                if legend_row(ui, shown, color, class_label(&class, false), n, "") {
                    flip(&mut layers.filter.hidden_classes, &class);
                }
            }
        });
    }
    let Some(p) = &layers.patches else { return };
    card(ui, |ui| {
        ui.horizontal(|ui| {
            if eye(ui, p.on, "Trident's patches") {
                run.push(("trident.show", json!({ "visible": !p.on })));
            }
            swatch(ui, p.color);
            ui.strong("Trident's patches");
            ui.weak(thousands(p.count));
        });
        card_note(ui, &p.note);
        if p.outdated {
            ui.colored_label(
                crate::theme::tokens::WARNING,
                "Made before the outlines were changed.",
            );
        }
        if ui.button("Trident folder…").clicked() {
            run.push(("trident.show", json!({ "window": true })));
        }
    });
}

/// Which layers a card lists.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Show {
    /// Everything on the slide: what was drawn, then what datasets and
    /// analyses brought.
    All,
    /// The shapes drawn here only.
    Drawn,
    /// The cells only.
    Cells,
}

/// One box per layer on the slide (the annotations drawn here, catalog
/// annotation layers, detections), each with its own legend. Returns
/// commands to run.
pub fn layers(
    ui: &mut egui::Ui,
    set: &Annotations,
    it: &mut Interaction,
    layers: &mut LayerList,
    show: Show,
) -> Vec<Edit> {
    let mut run: Vec<Edit> = Vec::new();
    let toggle = ui.input(|i| i.modifiers.command);
    ui.spacing_mut().item_spacing.y = 6.0;
    if show != Show::Cells {
        // Beside the channels there is less room for the list.
        let rows = if show == Show::All { 5.5 } else { 12.5 };
        my_annotations_card(ui, set, it, layers, toggle, rows, &mut run);
        qc_card(ui, set, layers, it, &mut run);
        trident_cards(ui, set, layers, it, &mut run);
    }
    if show == Show::All {
        let mut tags: Vec<&str> = set.all().iter().filter_map(catalog_layer).collect();
        tags.sort_unstable();
        tags.dedup();
        for tag in tags {
            catalog_card(ui, set, tag, layers, it);
        }
    }
    if show != Show::Drawn {
        let dets = std::mem::take(&mut layers.detections);
        for d in &dets {
            detection_card(ui, d, layers, it, &mut run);
        }
        layers.detections = dets;
        xenium_card(ui, layers, &mut run);
        transcript_card(ui, layers, &mut run);
    }
    if let Some(info) = &layers.info {
        let mut open = true;
        // Beside the card, not over it.
        let at = egui::pos2(ui.max_rect().right() + 24.0, ui.clip_rect().top());
        layer_details(ui.ctx(), info, at, &mut open);
        if !open {
            it.info_layer = None;
        }
    }
    run
}

/// What the dataset's mapping says about one published label, under its
/// class in the details window.
fn label_facts(ui: &mut egui::Ui, card: &Value) {
    let small = |s: &str| egui::RichText::new(s).small();
    ui.indent(card["published"].as_str().unwrap_or(""), |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut line = |s: String| ui.add(egui::Label::new(small(&s)).wrap());
        if let Some(m) = card["meaning"].as_str() {
            line(m.to_owned());
        }
        let marks = card["marks"].as_str().unwrap_or("");
        match card["published"].as_str().filter(|p| !p.is_empty()) {
            Some(p) => {
                let n = thousands(card["count"].as_u64().unwrap_or(0) as usize);
                line(format!("Published as \"{p}\" ({n}). {marks}."));
            }
            None => {
                line(format!("{marks}."));
            }
        }
        if let (Some(s), Some(url)) = (card["standard"].as_str(), card["url"].as_str()) {
            ui.horizontal_wrapped(|ui| {
                ui.label(small("Standard term:"));
                ui.hyperlink_to(small(s), url);
            });
        }
        for s in card["sources"].as_array().into_iter().flatten() {
            if let (Some(t), Some(url)) = (s["text"].as_str(), s["url"].as_str()) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(small("Source:"));
                    ui.hyperlink_to(small(t), url);
                });
            }
        }
    });
}

/// The details window of one layer (its [`crate::layer_info`] record).
fn layer_details(ctx: &egui::Context, info: &Value, at: egui::Pos2, open: &mut bool) {
    let title = info["title"].as_str().unwrap_or("Layer");
    egui::Window::new("About this layer")
        .default_pos(at)
        .open(open)
        .collapsible(false)
        .resizable(true)
        .default_width(380.0)
        .show(ctx, |ui| {
            ui.heading(title);
            let count = info["count"].as_u64().unwrap_or(0) as usize;
            let what = if info["kind"] == "detections" {
                "objects"
            } else {
                "shapes"
            };
            ui.weak(format!("{} {what}", thousands(count)));
            if let Some(d) = info["description"].as_str() {
                ui.add(egui::Label::new(d).wrap());
            }
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .max_height(420.0)
                .show(ui, |ui| {
                    egui::Grid::new("layer-details-grid")
                        .num_columns(2)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            for (label, key) in crate::layer_info::FIELDS {
                                let v = &info[*key];
                                if v.is_null()
                                    && matches!(
                                        *key,
                                        "source"
                                            | "dataset"
                                            | "homepage"
                                            | "check"
                                            | "classified_by"
                                    )
                                {
                                    continue;
                                }
                                ui.label(egui::RichText::new(*label).small().weak());
                                match v.as_str() {
                                    Some(s) if s.starts_with("https://") => {
                                        ui.hyperlink_to(s, s);
                                    }
                                    Some(s) => {
                                        ui.add(egui::Label::new(s).wrap());
                                    }
                                    None => {
                                        ui.weak("not stated");
                                    }
                                }
                                ui.end_row();
                            }
                            ui.label(egui::RichText::new("Classes").small().weak());
                            ui.vertical(|ui| {
                                let classes =
                                    info["classes"].as_array().cloned().unwrap_or_default();
                                if classes.is_empty() {
                                    ui.weak("none");
                                }
                                for c in classes {
                                    ui.horizontal_wrapped(|ui| {
                                        let col =
                                            |i: usize| c["color"][i].as_u64().unwrap_or(128) as u8;
                                        swatch(ui, [col(0), col(1), col(2)]);
                                        let n = c["count"].as_u64().unwrap_or(0) as usize;
                                        ui.label(format!(
                                            "{} ({})",
                                            c["label"].as_str().unwrap_or(""),
                                            thousands(n)
                                        ));
                                    });
                                    for p in c["published"].as_array().into_iter().flatten() {
                                        label_facts(ui, p);
                                    }
                                }
                                if info["each"].is_object() {
                                    label_facts(ui, &info["each"]);
                                }
                            });
                            ui.end_row();
                            if let Some(cols) =
                                info["measurements"].as_array().filter(|c| !c.is_empty())
                            {
                                ui.label(egui::RichText::new("Each has").small().weak());
                                ui.vertical(|ui| {
                                    ui.weak(format!("{} measurements", cols.len()));
                                    ui.horizontal_wrapped(|ui| {
                                        const SHOWN: usize = 40;
                                        for c in cols.iter().take(SHOWN) {
                                            ui.label(
                                                egui::RichText::new(c.as_str().unwrap_or(""))
                                                    .small(),
                                            );
                                        }
                                        if cols.len() > SHOWN {
                                            ui.weak(format!("and {} more", cols.len() - SHOWN));
                                        }
                                    });
                                });
                                ui.end_row();
                            }
                        });
                });
            if let Some(c) = info["citation"].as_str()
                && ui.button("Copy citation").clicked()
            {
                ui.ctx().copy_text(c.to_owned());
            }
        });
}

/// Compare the two people whose shapes are shown.
fn differences_row(
    ui: &mut egui::Ui,
    people: &std::collections::BTreeMap<&str, usize>,
    compared: Option<&Between>,
    layers: &LayerList,
    run: &mut Vec<Edit>,
) {
    let label = "Show where they differ";
    if compared.is_some() {
        if ui.selectable_label(true, label).clicked() {
            run.push(("view.differences", json!({ "off": true })));
        }
        if let Some(text) = &layers.differ {
            card_note(ui, text);
        }
        return;
    }
    let shown: Vec<&str> = people
        .keys()
        .copied()
        .filter(|p| !layers.people.hidden.contains(*p))
        .collect();
    let two = shown.len() == 2;
    let r = ui.add_enabled(two, egui::Button::selectable(false, label));
    let r = r.on_disabled_hover_text("Show just two people's shapes to compare them.");
    if r.clicked() {
        run.push((
            "view.differences",
            json!({ "first": shown[0], "second": shown[1] }),
        ));
    }
}

/// What two people's outlines have in common, in a line.
pub fn differences_text(d: &Differences, between: &Between, mpp: Option<f64>) -> String {
    let Some(dice) = d.dice() else {
        return "Neither has outlined an area here.".into();
    };
    let area = |px: f64| {
        let m = json!({ "area_px": px, "area_um2": mpp.map(|m| px * m * m) });
        size_text(&m, mpp.is_some()).unwrap_or_default()
    };
    format!(
        "Overlap {:.0}% (Dice). Both outlined {}; only {} {}; only {} {}.",
        100.0 * dice,
        area(d.both),
        between.first,
        area((d.first - d.both).max(0.0)),
        between.second,
        area((d.second - d.both).max(0.0)),
    )
}

/// The annotations drawn on this slide: their classes, then the list.
fn my_annotations_card(
    ui: &mut egui::Ui,
    set: &Annotations,
    it: &mut Interaction,
    layers: &mut LayerList,
    toggle: bool,
    rows: f32,
    run: &mut Vec<Edit>,
) {
    let mine: Vec<&Annotation> = set
        .all()
        .iter()
        .filter(|a| layer_of(a) == MY_ANNOTATIONS)
        .collect();
    let people = people_of(set);
    // The choice stays in reach while someone is switched off.
    let several = people.len() > 1 || people.keys().any(|p| layers.people.hidden.contains(*p));
    // The two compared, if both drew here.
    let compared = layers.people.between.clone().filter(|b| {
        [&b.first, &b.second]
            .iter()
            .all(|p| people.contains_key(p.as_str()))
    });
    let colors = people_colors(set, layers.people.by_person || compared.is_some());
    let all_on = !layers.hidden.contains(&patina_api::Layer::Annotations);
    let on = all_on && !layers.filter.hidden_sources.contains(MY_ANNOTATIONS);
    let legend = annotation_legend(set, mine.iter().copied());
    card(ui, |ui| {
        let count = if mine.is_empty() {
            "none yet".to_owned()
        } else {
            thousands(legend.iter().map(|(_, _, n)| n).sum())
        };
        let title = if several {
            "Annotations"
        } else {
            "My annotations"
        };
        if card_header(ui, on, title, &count, it, MY_ANNOTATIONS) {
            if on {
                layers
                    .filter
                    .hidden_sources
                    .insert(MY_ANNOTATIONS.to_owned());
            } else {
                layers.hidden.remove(&patina_api::Layer::Annotations);
                layers.filter.hidden_sources.remove(MY_ANNOTATIONS);
            }
        }
        if mine.is_empty() {
            let class = it.picked_class.as_deref().unwrap_or("no class");
            card_note(
                ui,
                &format!(
                    "Draw some with the Annotate tools; new shapes get {class}. Their classes show here."
                ),
            );
            return;
        }
        for (class, color, n) in legend {
            let shown = !layers.filter.hidden_classes.contains(&class);
            if legend_row(ui, shown, color, class_label(&class, false), n, "") {
                flip(&mut layers.filter.hidden_classes, &class);
            }
        }
        if several {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Colour by").small().weak());
                for (label, by) in [("Class", false), ("Person", true)] {
                    if ui
                        .selectable_label(layers.people.by_person == by, label)
                        .clicked()
                    {
                        layers.people.by_person = by;
                    }
                }
            });
            let own = patina_core::people::colors(people.keys().copied());
            for (p, n) in &people {
                let shown = compared.as_ref().map_or_else(
                    || !layers.people.hidden.contains(*p),
                    |b| *p == b.first || *p == b.second,
                );
                if legend_row(ui, shown, own[*p], p, *n, "Drew these shapes") {
                    run.push(("view.person", json!({ "login": p, "on": !shown })));
                }
            }
            differences_row(ui, &people, compared.as_ref(), layers, run);
        }
        ui.separator();
        // Rows as long as the names would widen the card, and drawing every
        // row of a slide with thousands is slow.
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("annotation-list")
            .max_height(rows * (height + ui.spacing().item_spacing.y))
            .auto_shrink([false, true])
            .show_rows(ui, height, mine.len(), |ui, range| {
                for a in &mine[range] {
                    ui.horizontal(|ui| {
                        let person = colors.as_ref().and_then(|c| c.get(drawn_by(a)?));
                        let class = || a.display_color(set.classes());
                        swatch(ui, person.copied().unwrap_or_else(class));
                        let mut label = display_name(a);
                        if a.locked {
                            label += "  [locked]";
                        }
                        let on = set.is_selected(&a.id);
                        if ui
                            .add(egui::Button::selectable(on, label).truncate())
                            .clicked()
                        {
                            run.push((
                                "objects.select",
                                json!({ "ids": [a.id], "toggle": toggle }),
                            ));
                            // Like QuPath, picking from the list centres the view on it.
                            run.push(("view.set", json!({ "look_at": a.id })));
                        }
                    });
                }
            });
    });
}

/// The selected annotation: its name, size and class, and what can be done
/// with the selection. The rest of its record folds away.
pub fn selected(
    ui: &mut egui::Ui,
    set: &Annotations,
    (microns_per_pixel, size): (Option<f64>, Option<[f64; 2]>),
    run: &mut Vec<Edit>,
) {
    use crate::icons as ic;
    let Some(a) = set.primary() else { return };
    let n = set.selected_ids().len();
    let m = a.measurements(microns_per_pixel, size);
    ui.horizontal(|ui| {
        swatch(ui, a.display_color(set.classes()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ic::button(
                ui,
                ic::CLOSE,
                "Close selection",
                "Clear the selection (Esc)",
            )
            .clicked()
            {
                run.push(("objects.select", json!({ "ids": [] })));
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let title = if n > 1 {
                    format!("{n} selected")
                } else {
                    let named = a.name.clone().filter(|s| !s.is_empty());
                    named.unwrap_or_else(|| shape_name(a))
                };
                ui.add(egui::Label::new(egui::RichText::new(title).strong().size(15.0)).truncate());
            });
        });
    });
    // The one number people look for: the size.
    let place = is_place_to_check(a);
    if n == 1
        && let Some(big) = (if place {
            Some("Place to check".to_owned())
        } else {
            size_text(&m, microns_per_pixel.is_some())
        })
    {
        ui.label(egui::RichText::new(big).size(20.0).strong());
        if m["past_edge"] == true && !place {
            ui.weak("The part on the slide. The outline runs past its edge.");
        }
    }
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        ui.weak("Class");
        let class = a.class.as_deref().unwrap_or("No class");
        ui.menu_button(ic::with_caret(ui, class), |ui| {
            for c in set.classes() {
                ui.horizontal(|ui| {
                    swatch(ui, c.color);
                    if ui.button(&c.name).clicked() {
                        run.push(("objects.set-class", json!({ "class": c.name })));
                        ui.close();
                    }
                });
            }
            if ui.button("No class").clicked() {
                run.push(("objects.set-class", json!({ "class": "" })));
                ui.close();
            }
        })
        .response
        .widget_info(|| {
            egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, "Set class")
        });
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if ui.button("Properties…").clicked() {
            run.push(("objects.properties", json!({})));
        }
        let (code, name, id) = if a.locked {
            (ic::LOCK_OPEN, "Unlock", "objects.unlock")
        } else {
            (ic::LOCK, "Lock", "objects.lock")
        };
        if ic::button(ui, code, name, name).clicked() {
            run.push((id, json!({})));
        }
        if ic::button(ui, ic::TRASH, "Delete", "Delete (Backspace)").clicked() {
            // All that is selected, also where one point is picked.
            run.push(("edit.delete", json!({ "ids": set.selected_ids() })));
        }
        let areas = set.selected().filter(|a| a.shape.is_area()).count();
        if areas >= 2 && ui.button("Merge").clicked() {
            run.push(("objects.merge", json!({})));
        }
    });
    if let Some(d) = a.description.as_deref().filter(|d| !d.is_empty()) {
        ui.label(d);
    }
    egui::CollapsingHeader::new("Details")
        .id_salt("annotation-details")
        .default_open(false)
        .show(ui, |ui| {
            egui::Grid::new("annotation-props")
                .num_columns(2)
                .show(ui, |ui| {
                    let mut row = |k: &str, v: String| {
                        ui.weak(k);
                        ui.add(egui::Label::new(v).truncate());
                        ui.end_row();
                    };
                    row("Type", a.shape.kind().to_owned());
                    for (key, label, unit) in SIZES {
                        // Show µm when known, otherwise pixels.
                        if key.ends_with("_px") && microns_per_pixel.is_some() {
                            continue;
                        }
                        if let Some(v) = m[key].as_f64() {
                            row(label, format!("{v:.1} {unit}").trim().to_owned());
                        }
                    }
                    if let Some(au) = &a.author {
                        row("Author", au.clone());
                    }
                    if let Some(c) = &a.created {
                        row("Created", c.clone());
                    }
                    row("ID", a.id.clone());
                });
        });
}

const SIZES: [(&str, &str, &str); 7] = [
    ("area_um2", "Area", "µm²"),
    ("perimeter_um", "Perimeter", "µm"),
    ("length_um", "Length", "µm"),
    ("area_px", "Area", "px²"),
    ("perimeter_px", "Perimeter", "px"),
    ("length_px", "Length", "px"),
    ("num_points", "Points", ""),
];

fn shape_name(a: &Annotation) -> String {
    let k = a.shape.kind();
    let mut c = k.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// A box of the PHI check that nobody has judged: it says where to look, and
/// its area is not the ink's.
fn is_place_to_check(a: &Annotation) -> bool {
    a.extra.contains_key("phi") && a.class.as_deref() == Some(patina_core::review::CANDIDATE_CLASS)
}

/// A shape's size in the unit that reads best: 0.42 mm², 310 µm.
fn size_text(m: &Value, microns: bool) -> Option<String> {
    if let Some(n) = m["num_points"].as_u64() {
        return Some(format!("{n} point{}", if n == 1 { "" } else { "s" }));
    }
    if !microns {
        return m["area_px"]
            .as_f64()
            .map(|v| format!("{} px²", thousands(v.round() as usize)))
            .or_else(|| m["length_px"].as_f64().map(|v| format!("{v:.0} px")));
    }
    let area = m["area_um2"].as_f64().map(|v| {
        if v >= 10_000.0 {
            format!("{:.2} mm²", v / 1e6)
        } else {
            format!("{v:.0} µm²")
        }
    });
    area.or_else(|| {
        m["length_um"].as_f64().map(|v| {
            if v >= 1000.0 {
                format!("{:.2} mm", v / 1000.0)
            } else {
                format!("{v:.1} µm")
            }
        })
    })
}

/// A distinct colour for the nth class added by hand.
pub(crate) fn class_color(n: usize) -> [u8; 3] {
    const P: [[u8; 3]; 8] = [
        [31, 119, 180],
        [255, 127, 14],
        [44, 160, 44],
        [214, 39, 40],
        [148, 103, 189],
        [140, 86, 75],
        [227, 119, 194],
        [23, 190, 207],
    ];
    P[n % P.len()]
}

/// The properties dialog's working copy.
#[derive(Debug, Clone)]
pub struct PropsDraft {
    pub id: String,
    pub name: String,
    pub class: String,
    pub locked: bool,
    pub description: String,
}

impl PropsDraft {
    pub fn of(a: &Annotation) -> Self {
        Self {
            id: a.id.clone(),
            name: a.name.clone().unwrap_or_default(),
            class: a.class.clone().unwrap_or_default(),
            locked: a.locked,
            description: a.description.clone().unwrap_or_default(),
        }
    }
}

/// The "Set properties" window. Returns the draft back while it stays open,
/// and an `objects.update` edit when the person presses OK.
pub fn properties_window(
    ctx: &egui::Context,
    mut d: PropsDraft,
    classes: &[PathClass],
) -> (Option<PropsDraft>, Option<Edit>) {
    let mut open = !crate::dialog::escape(ctx);
    let mut ok = false;
    let mut cancel = false;
    crate::dialog::window("Annotation properties", ctx)
        .resizable(false)
        .open(&mut open)
        .show(ctx, |ui| {
            egui::Grid::new("props-dialog")
                .num_columns(2)
                .show(ui, |ui| {
                    let l = ui.label("Name");
                    let r = ui.text_edit_singleline(&mut d.name).labelled_by(l.id);
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        ok = true;
                    }
                    ui.end_row();
                    let l = ui.label("Class");
                    egui::ComboBox::from_id_salt("props-class")
                        .selected_text(if d.class.is_empty() { "None" } else { &d.class })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut d.class, String::new(), "None");
                            for c in classes {
                                ui.selectable_value(&mut d.class, c.name.clone(), &c.name);
                            }
                        })
                        .response
                        .labelled_by(l.id);
                    ui.end_row();
                    let l = ui.label("Locked");
                    ui.checkbox(&mut d.locked, "").labelled_by(l.id);
                    ui.end_row();
                    let l = ui.label("Description");
                    ui.text_edit_multiline(&mut d.description).labelled_by(l.id);
                    ui.end_row();
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(crate::theme::primary_button("OK")).clicked() {
                    ok = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
    if ok {
        let edit = (
            "objects.update",
            json!({
                "id": d.id,
                "name": d.name.trim(),
                "class": d.class,
                "locked": d.locked,
                "description": d.description.trim(),
            }),
        );
        return (None, Some(edit));
    }
    if cancel || !open {
        return (None, None);
    }
    (Some(d), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outline_is_cut_where_it_turns_back() {
        let p = |v: &[(f32, f32)]| v.iter().map(|&(x, y)| Pos2::new(x, y)).collect::<Vec<_>>();
        let square = p(&[(0., 0.), (9., 0.), (9., 9.), (0., 9.)]);
        assert_eq!(runs(&square, true), (vec![square.clone()], true));
        assert_eq!(runs(&square, false), (vec![square.clone()], false));
        // Points that fall together are one, also where they turn back (#672).
        let close = p(&[
            (0., 0.),
            (9., 0.),
            (9.05, 0.),
            (8.98, 0.),
            (9., 9.),
            (0., 9.),
        ]);
        assert_eq!(runs(&close, true), (vec![square], true));
        let speck = p(&[(3., 3.), (3.02, 3.), (3., 3.02)]);
        assert_eq!(runs(&speck, true), (vec![p(&[(3., 3.)])], true));
        let flat = p(&[(0., 0.), (5., 1.), (9., 0.)]);
        assert_eq!(
            runs(&flat, true),
            (
                vec![p(&[(0., 0.), (5., 1.), (9., 0.)]), p(&[(9., 0.), (0., 0.)])],
                false
            )
        );
    }

    /// The shapes `paint` draws for `set` at `zoom`, in drawing order.
    fn painted(set: &Annotations, zoom: f64) -> Vec<egui::Shape> {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Vec2::new(0.0, 0.0), 800.0, 600.0);
        let vp = Viewport {
            center: Vec2::new(5000.0, 5000.0),
            zoom,
        };
        let opts = PaintOptions {
            show: true,
            fill: true,
            names: true,
            labels: Default::default(),
            hidden: Default::default(),
            read_only: false,
            people: None,
        };
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let painter = ui.ctx().layer_painter(egui::LayerId::background());
            let it = Interaction::default();
            paint(&painter, set, &it, Tool::Move, &vp, screen, None, &opts);
        });
        out.textures_delta.clear();
        out.shapes.into_iter().map(|c| c.shape).collect()
    }

    fn label_boxes(shapes: &[egui::Shape]) -> Vec<usize> {
        shapes
            .iter()
            .enumerate()
            .filter(|(_, s)| matches!(s, egui::Shape::Rect(r) if r.fill == Color32::from_black_alpha(170)))
            .map(|(i, _)| i)
            .collect()
    }

    #[test]
    fn names_skip_specks_and_sit_above_every_fill() {
        // N25: at fit view a 1000 px tumour region is a speck and its name
        // used to pile up with its neighbours', under the next region's fill.
        let mut set = Annotations::new(1);
        for (i, x) in [3000.0, 4000.0, 5000.0].into_iter().enumerate() {
            let mut a = Annotation::new(
                String::new(),
                Shape::rect_from_corners([x, 4500.0], [x + 1000.0, 5500.0]),
            );
            a.name = Some(format!("Region {i}"));
            set.add(a);
        }
        // Fit view: each region is 10 points across, too small to name.
        assert!(label_boxes(&painted(&set, 0.01)).is_empty());
        // Zoomed in: each is 200 points across and named, and every name
        // comes after every shape's fill.
        let shapes = painted(&set, 0.2);
        let boxes = label_boxes(&shapes);
        assert_eq!(boxes.len(), 3);
        let last_fill = shapes
            .iter()
            .rposition(|s| matches!(s, egui::Shape::Mesh(_)))
            .expect("filled regions");
        assert!(boxes[0] > last_fill, "a name is under a later fill");
    }

    #[test]
    fn names_keep_clear_of_each_other() {
        // One name on another can't be read (#469). Five squares lie almost
        // in one place, so there is room for three of their names.
        let mut set = Annotations::new(1);
        let mut last = String::new();
        for i in 0..5 {
            let x = 4000.0 + 20.0 * f64::from(i);
            let mut a = Annotation::new(
                String::new(),
                Shape::rect_from_corners([x, 4500.0], [x + 1000.0 - 20.0 * f64::from(i), 5500.0]),
            );
            a.name = Some(format!("Region {i}"));
            last = set.add(a);
        }
        let names = |set: &Annotations| {
            let shapes = painted(set, 0.2);
            let boxes: Vec<ERect> = shapes
                .iter()
                .filter_map(|s| match s {
                    egui::Shape::Rect(r) if r.fill == Color32::from_black_alpha(170) => {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .collect();
            for (i, a) in boxes.iter().enumerate() {
                assert!(!boxes[..i].iter().any(|b| b.intersects(*a)), "{boxes:?}");
            }
            let words: Vec<String> = shapes
                .iter()
                .filter_map(|s| match s {
                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
            words
        };
        set.select(&[]);
        assert_eq!(names(&set), ["Region 0", "Region 1", "Region 2"]);
        // The selected one is named before any other.
        set.select(&[last]);
        assert_eq!(names(&set), ["Region 4", "Region 0", "Region 1"]);
    }

    #[test]
    fn counts_get_thousands_separators() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(443_514), "443,514");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }

    #[test]
    fn paths_need_enough_distinct_points() {
        let dup = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 0.1], [10.0, 10.0]];
        let g = finish_path(Tool::Polygon, dup, 1.0).unwrap();
        // The near-duplicate is gone and the ring is closed.
        assert_eq!(g["geometry"]["coordinates"][0].as_array().unwrap().len(), 4);
        assert!(finish_path(Tool::Polygon, vec![[0.0, 0.0], [5.0, 5.0]], 1.0).is_none());
        assert!(finish_path(Tool::Polyline, vec![[0.0, 0.0], [5.0, 5.0]], 1.0).is_some());
    }
}
