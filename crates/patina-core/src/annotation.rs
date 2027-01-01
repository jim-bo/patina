//! Annotations: the shapes people (and agents) draw on a slide.
//!
//! The model follows QuPath's (see `docs/reference/qupath/annotations.md`):
//! every annotation has a shape in level-0 slide pixels, an optional name,
//! an optional classification whose colour it shows in, a lock flag and a
//! description. Patina adds a stable id, author, creation time and a
//! revision counter, which the server will need later.
//!
//! [`Annotations`] holds the annotations of one open slide with the
//! selection, the class list and an undo history. Every change goes through
//! [`Annotations::change`], which records an undo step, so edits made by a
//! person, a script or an agent can all be undone the same way.
//!
//! Reading and writing QuPath-compatible GeoJSON lives in
//! [`crate::geojson`].

use std::collections::BTreeSet;

use geo::orient::{Direction, Orient};
use geo::{
    Area, BooleanOps, BoundingRect, ConvexHull, Coord, LineString, MultiPolygon, Polygon, Simplify,
};

/// A point in level-0 slide pixels.
pub type Pt = [f64; 2];

/// Vertices used when an ellipse becomes a polygon (GeoJSON export, merge).
pub const ELLIPSE_VERTICES: usize = 72;

/// The geometry of an annotation, in level-0 slide pixels (y down).
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// Axis-aligned rectangle; `w` and `h` are positive.
    Rectangle { x: f64, y: f64, w: f64, h: f64 },
    /// Axis-aligned ellipse inside the box `x, y, w, h`.
    Ellipse { x: f64, y: f64, w: f64, h: f64 },
    /// A straight line from `a` to `b`.
    Line { a: Pt, b: Pt },
    /// An open path.
    Polyline(Vec<Pt>),
    /// One or more polygons, each with optional holes. Drawn polygons,
    /// brush strokes and the results of merge and subtract are all areas.
    Area(MultiPolygon<f64>),
    /// A set of points, such as manual cell counts.
    Points(Vec<Pt>),
}

impl Shape {
    /// A rectangle from two corners in any order.
    pub fn rect_from_corners(a: Pt, b: Pt) -> Self {
        let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
        Shape::Rectangle {
            x,
            y,
            w: (a[0] - b[0]).abs(),
            h: (a[1] - b[1]).abs(),
        }
    }

    /// An ellipse inside the box with these two corners.
    pub fn ellipse_from_corners(a: Pt, b: Pt) -> Self {
        match Self::rect_from_corners(a, b) {
            Shape::Rectangle { x, y, w, h } => Shape::Ellipse { x, y, w, h },
            _ => unreachable!(),
        }
    }

    /// A single polygon from its outer ring. The ring need not be closed.
    pub fn polygon(ring: &[Pt]) -> Self {
        Shape::Area(MultiPolygon::new(vec![Polygon::new(ring_of(ring), vec![])]))
    }

    /// Short lowercase kind name: `rectangle`, `ellipse`, `line`,
    /// `polyline`, `polygon` or `points`.
    pub fn kind(&self) -> &'static str {
        match self {
            Shape::Rectangle { .. } => "rectangle",
            Shape::Ellipse { .. } => "ellipse",
            Shape::Line { .. } => "line",
            Shape::Polyline(_) => "polyline",
            Shape::Area(_) => "polygon",
            Shape::Points(_) => "points",
        }
    }

    /// True for shapes that enclose an area.
    pub fn is_area(&self) -> bool {
        matches!(
            self,
            Shape::Rectangle { .. } | Shape::Ellipse { .. } | Shape::Area(_)
        )
    }

    /// The shape as polygons, for area shapes. Ellipses are approximated
    /// with [`ELLIPSE_VERTICES`] vertices.
    pub fn to_multi_polygon(&self) -> Option<MultiPolygon<f64>> {
        match self {
            Shape::Rectangle { x, y, w, h } => Some(MultiPolygon::new(vec![Polygon::new(
                ring_of(&[[*x, *y], [x + w, *y], [x + w, y + h], [*x, y + h]]),
                vec![],
            )])),
            Shape::Ellipse { x, y, w, h } => {
                let (cx, cy, rx, ry) = (x + w / 2.0, y + h / 2.0, w / 2.0, h / 2.0);
                let ring: Vec<Pt> = (0..ELLIPSE_VERTICES)
                    .map(|i| {
                        let t = i as f64 / ELLIPSE_VERTICES as f64 * std::f64::consts::TAU;
                        [cx + rx * t.cos(), cy + ry * t.sin()]
                    })
                    .collect();
                Some(MultiPolygon::new(vec![Polygon::new(
                    ring_of(&ring),
                    vec![],
                )]))
            }
            Shape::Area(mp) => Some(mp.clone()),
            _ => None,
        }
    }

    /// Area in square slide pixels; zero for lines and points.
    pub fn area(&self) -> f64 {
        match self {
            Shape::Rectangle { w, h, .. } => w * h,
            Shape::Ellipse { w, h, .. } => std::f64::consts::PI * w * h / 4.0,
            Shape::Area(mp) => mp.unsigned_area(),
            _ => 0.0,
        }
    }

    /// The area of the part on a slide of `size` pixels, where some of the
    /// shape lies beyond its edge.
    pub fn area_within(&self, [w, h]: [f64; 2]) -> Option<f64> {
        let [x0, y0, x1, y1] = self.bounds();
        if !self.is_area() || (x0 >= 0.0 && y0 >= 0.0 && x1 <= w && y1 <= h) {
            return None;
        }
        let slide = geo::Rect::new((0.0, 0.0), (w, h)).to_polygon();
        let part = self
            .to_multi_polygon()?
            .intersection(&MultiPolygon::from(slide));
        Some(part.unsigned_area())
    }

    /// Perimeter of an area, or length of a line, in slide pixels.
    pub fn length(&self) -> f64 {
        match self {
            Shape::Rectangle { w, h, .. } => 2.0 * (w + h),
            Shape::Ellipse { w, h, .. } => {
                // Ramanujan's approximation.
                let (a, b) = (w / 2.0, h / 2.0);
                std::f64::consts::PI * (3.0 * (a + b) - ((3.0 * a + b) * (a + 3.0 * b)).sqrt())
            }
            Shape::Line { a, b } => dist(*a, *b),
            Shape::Polyline(p) => path_length(p),
            Shape::Area(mp) => mp
                .iter()
                .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()))
                .map(|r| path_length(&pts_of(r)))
                .sum(),
            Shape::Points(_) => 0.0,
        }
    }

    /// Number of vertices (or points).
    pub fn vertex_count(&self) -> usize {
        match self {
            Shape::Rectangle { .. } => 4,
            Shape::Ellipse { .. } => ELLIPSE_VERTICES,
            Shape::Line { .. } => 2,
            Shape::Polyline(p) | Shape::Points(p) => p.len(),
            Shape::Area(mp) => mp
                .iter()
                .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()))
                .map(|r| r.0.len().saturating_sub(1))
                .sum(),
        }
    }

    /// Bounding box as `[min_x, min_y, max_x, max_y]`.
    pub fn bounds(&self) -> [f64; 4] {
        match self {
            Shape::Rectangle { x, y, w, h } | Shape::Ellipse { x, y, w, h } => {
                [*x, *y, x + w, y + h]
            }
            Shape::Line { a, b } => bounds_of([*a, *b].iter()),
            Shape::Polyline(p) | Shape::Points(p) => bounds_of(p.iter()),
            Shape::Area(mp) => mp
                .bounding_rect()
                .map(|r| [r.min().x, r.min().y, r.max().x, r.max().y])
                .unwrap_or([0.0; 4]),
        }
    }

    /// Move by `(dx, dy)` slide pixels.
    pub fn translate(&mut self, dx: f64, dy: f64) {
        let mv = |p: &mut Pt| {
            p[0] += dx;
            p[1] += dy;
        };
        match self {
            Shape::Rectangle { x, y, .. } | Shape::Ellipse { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            Shape::Line { a, b } => {
                mv(a);
                mv(b);
            }
            Shape::Polyline(p) | Shape::Points(p) => p.iter_mut().for_each(mv),
            Shape::Area(mp) => {
                use geo::Translate;
                mp.translate_mut(dx, dy);
            }
        }
    }

    /// Distance from `p` to the shape: zero inside an area, otherwise the
    /// distance to the nearest edge or point.
    pub fn distance_to(&self, p: Pt) -> f64 {
        match self {
            Shape::Line { a, b } => seg_dist(p, *a, *b),
            Shape::Polyline(pts) => pts
                .windows(2)
                .map(|w| seg_dist(p, w[0], w[1]))
                .fold(f64::INFINITY, f64::min),
            Shape::Points(pts) => pts
                .iter()
                .map(|q| dist(p, *q))
                .fold(f64::INFINITY, f64::min),
            Shape::Ellipse { x, y, w, h } => {
                let (cx, cy, rx, ry) = (x + w / 2.0, y + h / 2.0, w / 2.0, h / 2.0);
                let nx = (p[0] - cx) / rx.max(1e-9);
                let ny = (p[1] - cy) / ry.max(1e-9);
                let r = (nx * nx + ny * ny).sqrt();
                if r <= 1.0 {
                    0.0
                } else {
                    (r - 1.0) * rx.min(ry)
                }
            }
            _ => {
                let mp = self.to_multi_polygon().expect("area shape");
                use geo::Contains;
                if mp.contains(&geo::Point::new(p[0], p[1])) {
                    return 0.0;
                }
                mp.iter()
                    .flat_map(|poly| std::iter::once(poly.exterior()).chain(poly.interiors()))
                    .flat_map(|r| r.lines())
                    .map(|l| seg_dist(p, [l.start.x, l.start.y], [l.end.x, l.end.y]))
                    .fold(f64::INFINITY, f64::min)
            }
        }
    }

    /// The centre of the shape: the area centroid for areas, otherwise the
    /// mean of the vertices (a line's midpoint, a point set's centre).
    pub fn centre(&self) -> Pt {
        use geo::Centroid;
        if let Some(c) = self.to_multi_polygon().and_then(|mp| mp.centroid()) {
            return [c.x(), c.y()];
        }
        let v = self.vertices();
        let n = v.len().max(1) as f64;
        let s = v.iter().fold([0.0, 0.0], |a, p| [a[0] + p[0], a[1] + p[1]]);
        [s[0] / n, s[1] / n]
    }

    /// The shape's outline or points as a `geo` geometry, for tests such as
    /// "does this line cross that annotation".
    pub fn to_geometry(&self) -> geo::Geometry<f64> {
        match self {
            Shape::Line { a, b } => ring_of(&[*a, *b]).into(),
            Shape::Polyline(p) => ring_of(p).into(),
            Shape::Points(p) => geo::MultiPoint::from(p.clone()).into(),
            _ => self.to_multi_polygon().expect("area shape").into(),
        }
    }

    /// Editable vertices: the points a person can drag. Rectangles and
    /// ellipses are edited by their box instead, so they have none.
    pub fn vertices(&self) -> Vec<Pt> {
        match self {
            Shape::Line { a, b } => vec![*a, *b],
            Shape::Polyline(p) | Shape::Points(p) => p.clone(),
            Shape::Area(mp) => mp
                .iter()
                .flat_map(|poly| std::iter::once(poly.exterior()).chain(poly.interiors()))
                .flat_map(|r| {
                    let mut v = pts_of(r);
                    v.pop(); // closing vertex
                    v
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Move vertex `index` (as numbered by [`Shape::vertices`]) to `to`.
    pub fn move_vertex(&mut self, index: usize, to: Pt) {
        match self {
            Shape::Line { a, b } => {
                if index == 0 {
                    *a = to;
                } else {
                    *b = to;
                }
            }
            Shape::Polyline(p) | Shape::Points(p) => {
                if let Some(v) = p.get_mut(index) {
                    *v = to;
                }
            }
            Shape::Area(mp) => {
                let mut i = index;
                for poly in mp.0.iter_mut() {
                    let mut hit = None;
                    poly.exterior_mut(|r| {
                        let n = r.0.len().saturating_sub(1);
                        if i < n {
                            set_ring_vertex(r, i, to);
                            hit = Some(());
                        } else {
                            i -= n;
                        }
                    });
                    if hit.is_some() {
                        return;
                    }
                    poly.interiors_mut(|rings| {
                        for r in rings {
                            let n = r.0.len().saturating_sub(1);
                            if hit.is_none() && i < n {
                                set_ring_vertex(r, i, to);
                                hit = Some(());
                            } else if hit.is_none() {
                                i -= n;
                            }
                        }
                    });
                    if hit.is_some() {
                        return;
                    }
                }
            }
            _ => {}
        }
    }
}

fn set_ring_vertex(r: &mut LineString<f64>, i: usize, to: Pt) {
    let n = r.0.len();
    r.0[i] = Coord { x: to[0], y: to[1] };
    // Keep the ring closed.
    if i == 0 && n > 1 {
        r.0[n - 1] = r.0[0];
    }
}

/// A closed ring from points (closes it if needed).
pub fn ring_of(pts: &[Pt]) -> LineString<f64> {
    LineString::new(pts.iter().map(|p| Coord { x: p[0], y: p[1] }).collect())
}

/// The points of a line string.
pub fn pts_of(ls: &LineString<f64>) -> Vec<Pt> {
    ls.0.iter().map(|c| [c.x, c.y]).collect()
}

fn dist(a: Pt, b: Pt) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

fn path_length(p: &[Pt]) -> f64 {
    p.windows(2).map(|w| dist(w[0], w[1])).sum()
}

fn seg_dist(p: Pt, a: Pt, b: Pt) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
    };
    dist(p, [a[0] + t * dx, a[1] + t * dy])
}

fn bounds_of<'a>(pts: impl Iterator<Item = &'a Pt>) -> [f64; 4] {
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for p in pts {
        b[0] = b[0].min(p[0]);
        b[1] = b[1].min(p[1]);
        b[2] = b[2].max(p[0]);
        b[3] = b[3].max(p[1]);
    }
    if b[0].is_finite() { b } else { [0.0; 4] }
}

/// A circle as a polygon, for the brush.
pub fn circle(c: Pt, r: f64, vertices: usize) -> Polygon<f64> {
    let ring: Vec<Pt> = (0..vertices)
        .map(|i| {
            let t = i as f64 / vertices as f64 * std::f64::consts::TAU;
            [c[0] + r * t.cos(), c[1] + r * t.sin()]
        })
        .collect();
    Polygon::new(ring_of(&ring), vec![])
}

/// The area a round brush of radius `r` covers moving from `a` to `b`: the
/// convex hull of the two end circles.
pub fn brush_segment(a: Pt, b: Pt, r: f64) -> Polygon<f64> {
    const N: usize = 32;
    if dist(a, b) < 1e-9 {
        return circle(a, r, N);
    }
    let mut pts = circle(a, r, N).exterior().0.clone();
    pts.extend(circle(b, r, N).exterior().0.iter().copied());
    geo::MultiPoint::from(pts).convex_hull()
}

/// Union of two areas.
pub fn union(a: &MultiPolygon<f64>, b: &impl BooleanOps<Scalar = f64>) -> MultiPolygon<f64> {
    a.union(b)
}

/// `a` minus `b`.
pub fn difference(a: &MultiPolygon<f64>, b: &impl BooleanOps<Scalar = f64>) -> MultiPolygon<f64> {
    a.difference(b)
}

/// Everything that any of these covers. A hole stays a hole whichever way
/// its ring runs, which `geo::unary_union` alone goes by.
pub fn union_all(all: &[MultiPolygon<f64>]) -> MultiPolygon<f64> {
    let wound: Vec<MultiPolygon<f64>> = all.iter().map(|m| m.orient(Direction::Default)).collect();
    geo::unary_union(&wound)
}

/// A classification: a name and the colour annotations of that class are
/// drawn in, like QuPath's `PathClass`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathClass {
    pub name: String,
    pub color: [u8; 3],
}

impl PathClass {
    pub fn new(name: &str, color: [u8; 3]) -> Self {
        Self {
            name: name.to_owned(),
            color,
        }
    }

    /// The starting class list. The names follow QuPath's defaults so
    /// GeoJSON moves between the two without surprises; an asterisk marks
    /// classes meant to be ignored in measurements.
    pub fn defaults() -> Vec<PathClass> {
        vec![
            PathClass::new("Tumor", [200, 0, 0]),
            PathClass::new("Stroma", [150, 200, 150]),
            PathClass::new("Immune cells", [160, 90, 160]),
            PathClass::new("Necrosis", [0, 180, 180]),
            PathClass::new("Other", [255, 200, 0]),
            PathClass::new("Region*", [0, 0, 180]),
            PathClass::new("Ignore*", [180, 180, 180]),
            PathClass::new("Positive", [200, 50, 50]),
            PathClass::new("Negative", [112, 112, 225]),
            // Not one of QuPath's: what slide QC outlines, and what tells
            // measurements where the tissue ends.
            PathClass::new("Tissue", [60, 160, 90]),
        ]
    }

    /// The colour of a type of cell that a model names, where nobody chose
    /// one. The names are PanNuke's.
    pub fn cell_type_color(name: &str) -> Option<[u8; 3]> {
        Some(match name {
            "Neoplastic" => [200, 0, 0],
            "Inflammatory" => [60, 200, 60],
            "Connective" => [40, 110, 230],
            "Dead" => [255, 215, 0],
            "Epithelial" => [255, 130, 20],
            _ => return None,
        })
    }
}

/// Colour of cells with no class and no colour of their own.
pub const UNCLASSIFIED_COLOR: [u8; 3] = [255, 0, 0];

/// Colour of annotations with no class and no colour of their own: a grey
/// that no class has, the same in the browser's list (`NO_CLASS` in
/// `web-shell/src/lib/shell.svelte.js`) and on the slide.
pub const NO_CLASS_COLOR: [u8; 3] = [128, 132, 142];

/// One annotation.
#[derive(Debug, Clone, PartialEq)]
pub struct Annotation {
    /// Stable id, a UUID string (QuPath's feature `id`).
    pub id: String,
    pub shape: Shape,
    pub name: Option<String>,
    /// Name of a [`PathClass`].
    pub class: Option<String>,
    /// A colour of its own, overriding the class colour.
    pub color: Option<[u8; 3]>,
    /// Locked annotations cannot be moved, edited or deleted by tools.
    pub locked: bool,
    pub description: Option<String>,
    /// Who made it: a user name, or `agent` / `script` for automation.
    pub author: Option<String>,
    /// Creation time, RFC 3339, when the app knows the time.
    pub created: Option<String>,
    /// Who owns it, which can differ from the author (an agent may draw for
    /// a reader). Blinded reader studies show each reader only their own.
    pub owner: Option<String>,
    /// Hidden annotations stay in the data but are not drawn or picked.
    pub visible: bool,
    /// Bumped on every edit.
    pub revision: u32,
    /// GeoJSON properties Patina does not interpret (measurements, other
    /// tools' fields), kept so a round trip loses nothing.
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Annotation {
    pub fn new(id: String, shape: Shape) -> Self {
        Self {
            id,
            shape,
            name: None,
            class: None,
            color: None,
            locked: false,
            description: None,
            author: None,
            created: None,
            owner: None,
            visible: true,
            revision: 0,
            extra: serde_json::Map::new(),
        }
    }

    /// The colour to draw it in: its own, its class's, or the default.
    pub fn display_color(&self, classes: &[PathClass]) -> [u8; 3] {
        self.color
            .or_else(|| {
                let c = self.class.as_deref()?;
                classes.iter().find(|k| k.name == c).map(|k| k.color)
            })
            .unwrap_or(NO_CLASS_COLOR)
    }

    /// Area, perimeter or length and vertex count, in pixels and, when the
    /// pixel size is known, in µm. The area of an outline that runs past the
    /// edge of a slide of `size` pixels is that of the part on the slide, and
    /// `past_edge` says so.
    pub fn measurements(
        &self,
        microns_per_pixel: Option<f64>,
        size: Option<[f64; 2]>,
    ) -> serde_json::Value {
        let mut m = serde_json::Map::new();
        let s = &self.shape;
        let within = size.and_then(|size| s.area_within(size));
        let area = within.unwrap_or_else(|| s.area());
        if within.is_some() {
            m.insert("past_edge".into(), true.into());
        }
        if s.is_area() {
            m.insert("area_px".into(), area.into());
            m.insert("perimeter_px".into(), s.length().into());
        } else if !matches!(s, Shape::Points(_)) {
            m.insert("length_px".into(), s.length().into());
        }
        if let Shape::Points(p) = s {
            m.insert("num_points".into(), p.len().into());
        }
        if let Some(mpp) = microns_per_pixel {
            if s.is_area() {
                m.insert("area_um2".into(), (area * mpp * mpp).into());
                m.insert("perimeter_um".into(), (s.length() * mpp).into());
            } else if !matches!(s, Shape::Points(_)) {
                m.insert("length_um".into(), (s.length() * mpp).into());
            }
        }
        m.insert("vertices".into(), s.vertex_count().into());
        serde_json::Value::Object(m)
    }
}

/// A full copy of the annotations, for undo.
#[derive(Debug, Clone)]
struct Snapshot {
    label: String,
    /// See [`next_step`].
    step: u64,
    items: Vec<Annotation>,
    classes: Vec<PathClass>,
}

/// A number for a change that can be undone, higher than that of every
/// change before it, whatever was changed.
pub fn next_step() -> u64 {
    static STEP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    STEP.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Most undo steps kept.
pub const UNDO_LIMIT: usize = 100;
/// Like QuPath, stop recording undo steps when there are very many
/// annotations, because each step is a full copy.
pub const UNDO_MAX_OBJECTS: usize = 20_000;

/// The annotations of one slide, with selection, classes and undo.
#[derive(Debug, Clone)]
pub struct Annotations {
    items: Vec<Annotation>,
    classes: Vec<PathClass>,
    /// Selected ids, in the order they were selected.
    selected: Vec<String>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Bumped on every change and selection, so views know when to redraw.
    generation: u64,
    /// Bumped on every change but not on selecting, so a store knows when
    /// to save.
    edits: u64,
    rng: u64,
}

impl Default for Annotations {
    fn default() -> Self {
        Self::new(0x5eed_1234_abcd_ef01)
    }
}

impl Annotations {
    /// An empty set with QuPath's default classes. `seed` feeds the id
    /// generator; give each session a different one (the time is fine).
    pub fn new(seed: u64) -> Self {
        Self {
            items: Vec::new(),
            classes: PathClass::defaults(),
            selected: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            generation: 0,
            edits: 0,
            rng: seed | 1,
        }
    }

    /// A fresh random id in UUID v4 form, which no annotation here has.
    pub fn new_id(&mut self) -> String {
        loop {
            let id = self.random_id();
            if self.get(&id).is_none() {
                return id;
            }
        }
    }

    fn random_id(&mut self) -> String {
        let mut next = || {
            // splitmix64
            self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.rng;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        let (a, b) = (next(), next());
        let b = (b & 0x3fff_ffff_ffff_ffff) | 0x8000_0000_0000_0000;
        let a = (a & 0xffff_ffff_ffff_0fff) | 0x0000_0000_0000_4000;
        format!(
            "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            a >> 32,
            (a >> 16) & 0xffff,
            a & 0xffff,
            b >> 48,
            b & 0xffff_ffff_ffff
        )
    }

    pub fn all(&self) -> &[Annotation] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&Annotation> {
        self.items.iter().find(|a| a.id == id)
    }

    pub fn classes(&self) -> &[PathClass] {
        &self.classes
    }

    pub fn class(&self, name: &str) -> Option<&PathClass> {
        self.classes.iter().find(|c| c.name == name)
    }

    /// Goes up with every change and every selection: draw again.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Goes up with every change to the annotations or classes, and not with
    /// the selection: something is there to save.
    pub fn edits(&self) -> u64 {
        self.edits
    }

    fn edited(&mut self) {
        self.generation += 1;
        self.edits += 1;
    }

    // ---- selection (not undoable, like QuPath) ----

    pub fn selected_ids(&self) -> &[String] {
        &self.selected
    }

    pub fn selected(&self) -> impl Iterator<Item = &Annotation> {
        self.selected.iter().filter_map(|id| self.get(id))
    }

    /// The most recently selected annotation.
    pub fn primary(&self) -> Option<&Annotation> {
        self.selected.last().and_then(|id| self.get(id))
    }

    pub fn is_selected(&self, id: &str) -> bool {
        self.selected.iter().any(|s| s == id)
    }

    /// Replace the selection. Unknown ids are ignored.
    pub fn select(&mut self, ids: &[String]) {
        self.selected = ids
            .iter()
            .filter(|id| self.get(id).is_some())
            .cloned()
            .collect();
        self.generation += 1;
    }

    /// Add or remove one id from the selection.
    pub fn toggle_selected(&mut self, id: &str) {
        if let Some(i) = self.selected.iter().position(|s| s == id) {
            self.selected.remove(i);
        } else if self.get(id).is_some() {
            self.selected.push(id.to_owned());
        }
        self.generation += 1;
    }

    pub fn select_all(&mut self) {
        self.selected = self.items.iter().map(|a| a.id.clone()).collect();
        self.generation += 1;
    }

    pub fn clear_selection(&mut self) {
        if !self.selected.is_empty() {
            self.selected.clear();
            self.generation += 1;
        }
    }

    /// Visible annotations picked by a selection-mode shape, as in QuPath's
    /// selection mode: with an area, those whose centre lies inside it;
    /// with a line or polyline, those it crosses or touches.
    pub fn ids_in(&self, shape: &Shape) -> Vec<String> {
        use geo::{Contains, Intersects};
        let area = shape.to_multi_polygon();
        let line = shape.to_geometry();
        self.items
            .iter()
            .filter(|a| a.visible)
            .filter(|a| match &area {
                Some(mp) => {
                    let c = a.shape.centre();
                    mp.contains(&geo::Point::new(c[0], c[1]))
                }
                None => match a.shape.to_multi_polygon() {
                    Some(mp) => mp.intersects(&line),
                    None => a.shape.to_geometry().intersects(&line),
                },
            })
            .map(|a| a.id.clone())
            .collect()
    }

    /// The topmost annotation within `tolerance` slide pixels of `p`.
    /// Among overlapping areas the smallest wins, so a region drawn inside
    /// a larger one can still be picked.
    pub fn hit_test(&self, p: Pt, tolerance: f64) -> Option<&Annotation> {
        self.hit_test_where(p, tolerance, |_| true)
    }

    /// [`Self::hit_test`] among the annotations `on_screen` says are drawn.
    pub fn hit_test_where(
        &self,
        p: Pt,
        tolerance: f64,
        on_screen: impl Fn(&Annotation) -> bool,
    ) -> Option<&Annotation> {
        self.items
            .iter()
            .rev()
            .filter(|a| a.visible && on_screen(a) && a.shape.distance_to(p) <= tolerance)
            .min_by(|a, b| {
                let key = |x: &Annotation| {
                    if x.shape.is_area() {
                        x.shape.area()
                    } else {
                        0.0
                    }
                };
                key(a).total_cmp(&key(b))
            })
    }

    // ---- changes (undoable) ----

    /// Make a change that can be undone as one step named `label`.
    /// Annotations whose content changed get their revision bumped.
    pub fn change<R>(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Vec<Annotation>, &mut Vec<PathClass>) -> R,
    ) -> R {
        let before = Snapshot {
            label: label.to_owned(),
            step: next_step(),
            items: self.items.clone(),
            classes: self.classes.clone(),
        };
        let r = f(&mut self.items, &mut self.classes);
        for a in &mut self.items {
            if let Some(old) = before.items.iter().find(|o| o.id == a.id)
                && old != a
                && old.revision == a.revision
            {
                a.revision += 1;
            }
        }
        if before.items != self.items || before.classes != self.classes {
            if self.items.len().max(before.items.len()) <= UNDO_MAX_OBJECTS {
                self.undo.push(before);
                if self.undo.len() > UNDO_LIMIT {
                    self.undo.remove(0);
                }
            } else {
                self.undo.clear();
            }
            self.redo.clear();
            self.prune_selection();
            self.edited();
        }
        r
    }

    fn prune_selection(&mut self) {
        let items = &self.items;
        self.selected.retain(|id| items.iter().any(|a| &a.id == id));
    }

    /// Add an annotation (giving it an id if it has none) and return its id.
    pub fn add(&mut self, mut a: Annotation) -> String {
        if a.id.is_empty() || self.get(&a.id).is_some() {
            a.id = self.new_id();
        }
        let id = a.id.clone();
        let label = format!("Add {}", a.shape.kind());
        self.change(&label, |items, _| items.push(a));
        id
    }

    /// Replace every annotation with `items`, as when a slide's saved
    /// annotations are loaded. Not an undo step: undo and redo are cleared.
    pub fn load(&mut self, items: Vec<Annotation>, classes: Vec<PathClass>) {
        for c in classes {
            if !self.classes.iter().any(|k| k.name == c.name) {
                self.classes.push(c);
            }
        }
        self.items = items;
        self.selected.clear();
        self.undo.clear();
        self.redo.clear();
        self.edited();
    }

    /// Take in `items` saved elsewhere without losing this session's undo
    /// history, so undo still reverses only changes made here. `theirs`
    /// names the annotations the other side added, changed or deleted;
    /// each undo and redo step gets those as they now are, and anything
    /// in `items` that is not here yet counts as theirs too. Not an undo
    /// step itself. Selection is kept where it still exists.
    pub fn absorb(&mut self, items: Vec<Annotation>, classes: Vec<PathClass>, theirs: &[String]) {
        for c in classes {
            if !self.classes.iter().any(|k| k.name == c.name) {
                self.classes.push(c);
            }
        }
        let mut theirs: BTreeSet<String> = theirs.iter().cloned().collect();
        for a in &items {
            if self.get(&a.id).is_none() {
                theirs.insert(a.id.clone());
            }
        }
        let classes = self.classes.clone();
        for snap in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            for id in &theirs {
                let now = items.iter().find(|a| &a.id == id);
                match (snap.items.iter().position(|a| &a.id == id), now) {
                    (Some(i), Some(a)) => snap.items[i] = a.clone(),
                    (Some(i), None) => {
                        snap.items.remove(i);
                    }
                    (None, Some(a)) => snap.items.push(a.clone()),
                    (None, None) => {}
                }
            }
            for c in &classes {
                if !snap.classes.iter().any(|k| k.name == c.name) {
                    snap.classes.push(c.clone());
                }
            }
        }
        self.items = items;
        self.prune_selection();
        self.edited();
    }

    /// Remove the property `key` from these annotations, here and in every
    /// undo and redo step (a mark that no longer applies, such as a settled
    /// conflict). Not an undo step. Returns how many lost it.
    pub fn unmark(&mut self, ids: &[String], key: &str) -> usize {
        let mut n = 0;
        for a in self.items.iter_mut().filter(|a| ids.contains(&a.id)) {
            n += usize::from(a.extra.remove(key).is_some());
        }
        for snap in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            for a in snap.items.iter_mut().filter(|a| ids.contains(&a.id)) {
                a.extra.remove(key);
            }
        }
        if n > 0 {
            self.edited();
        }
        n
    }

    /// Give an annotation the property `key`, here and in every undo and
    /// redo step (a mark about it, not an edit of it). Not an undo step.
    pub fn mark(&mut self, id: &str, key: &str, value: &serde_json::Value) {
        let steps = self.undo.iter_mut().chain(self.redo.iter_mut());
        for a in self
            .items
            .iter_mut()
            .chain(steps.flat_map(|s| s.items.iter_mut()))
            .filter(|a| a.id == id)
        {
            a.extra.insert(key.to_owned(), value.clone());
        }
        self.edited();
    }

    /// Add many annotations as one undo step, adding unknown classes to the
    /// class list. Returns the ids.
    pub fn add_many(
        &mut self,
        label: &str,
        anns: Vec<Annotation>,
        new_classes: Vec<PathClass>,
    ) -> Vec<String> {
        let mut anns = anns;
        let mut seen: BTreeSet<String> = self.items.iter().map(|a| a.id.clone()).collect();
        for a in &mut anns {
            while a.id.is_empty() || seen.contains(&a.id) {
                a.id = self.random_id();
            }
            seen.insert(a.id.clone());
        }
        let ids = anns.iter().map(|a| a.id.clone()).collect();
        self.change(label, |items, classes| {
            for c in new_classes {
                if !classes.iter().any(|k| k.name == c.name) {
                    classes.push(c);
                }
            }
            items.extend(anns);
        });
        ids
    }

    /// Delete these annotations, skipping locked ones unless `force`.
    /// Returns how many were deleted.
    pub fn remove(&mut self, ids: &[String], force: bool) -> usize {
        let n = self.items.len();
        self.change("Delete", |items, _| {
            items.retain(|a| !(ids.contains(&a.id) && (force || !a.locked)));
        });
        n - self.items.len()
    }

    /// Edit one annotation as an undo step. Returns `false` if there is no
    /// such annotation.
    pub fn edit(&mut self, id: &str, label: &str, f: impl FnOnce(&mut Annotation)) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        self.change(label, |items, _| {
            if let Some(a) = items.iter_mut().find(|a| a.id == id) {
                f(a);
            }
        });
        true
    }

    /// Add a class, or recolour it if it exists.
    pub fn set_class_color(&mut self, name: &str, color: [u8; 3]) {
        self.change("Set class colour", |_, classes| {
            match classes.iter_mut().find(|c| c.name == name) {
                Some(c) => c.color = color,
                None => classes.push(PathClass::new(name, color)),
            }
        });
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Label of the step [`Annotations::undo`] would undo.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }

    /// The number of the step [`Annotations::undo`] would undo, to tell
    /// whether it was made before or after some other change ([`next_step`]).
    pub fn undo_step(&self) -> Option<u64> {
        self.undo.last().map(|s| s.step)
    }

    pub fn redo_step(&self) -> Option<u64> {
        self.redo.last().map(|s| s.step)
    }

    /// Undo the last change. Returns its label.
    pub fn undo(&mut self) -> Option<String> {
        let s = self.undo.pop()?;
        let label = s.label.clone();
        let now = Snapshot {
            label: s.label,
            step: s.step,
            items: std::mem::replace(&mut self.items, s.items),
            classes: std::mem::replace(&mut self.classes, s.classes),
        };
        self.redo.push(now);
        self.prune_selection();
        self.edited();
        Some(label)
    }

    /// Redo the last undone change. Returns its label.
    pub fn redo(&mut self) -> Option<String> {
        let s = self.redo.pop()?;
        let label = s.label.clone();
        let now = Snapshot {
            label: s.label,
            step: s.step,
            items: std::mem::replace(&mut self.items, s.items),
            classes: std::mem::replace(&mut self.classes, s.classes),
        };
        self.undo.push(now);
        self.prune_selection();
        self.edited();
        Some(label)
    }

    // ---- shape operations on the selection ----

    /// Merge the selected area annotations into one (the first selected
    /// keeps its name and class). Returns the merged id.
    pub fn merge_selected(&mut self) -> Result<String, String> {
        let sel: Vec<&Annotation> = self.selected().filter(|a| a.shape.is_area()).collect();
        if sel.len() < 2 {
            return Err("select two or more area annotations to merge".into());
        }
        if sel.iter().any(|a| a.locked) {
            return Err("a selected annotation is locked".into());
        }
        let mut acc = sel[0].shape.to_multi_polygon().expect("area");
        for a in &sel[1..] {
            acc = acc.union(&a.shape.to_multi_polygon().expect("area"));
        }
        let keep = sel[0].id.clone();
        let drop: Vec<String> = sel[1..].iter().map(|a| a.id.clone()).collect();
        self.change("Merge", |items, _| {
            items.retain(|a| !drop.contains(&a.id));
            if let Some(a) = items.iter_mut().find(|a| a.id == keep) {
                a.shape = Shape::Area(acc);
            }
        });
        self.selected = vec![keep.clone()];
        Ok(keep)
    }

    /// Subtract every other selected area from the first selected one.
    pub fn subtract_selected(&mut self) -> Result<String, String> {
        let sel: Vec<&Annotation> = self.selected().filter(|a| a.shape.is_area()).collect();
        if sel.len() < 2 {
            return Err(
                "select the annotation to cut from first, then the ones to cut away".into(),
            );
        }
        if sel[0].locked {
            return Err("the first selected annotation is locked".into());
        }
        let mut acc = sel[0].shape.to_multi_polygon().expect("area");
        for a in &sel[1..] {
            acc = acc.difference(&a.shape.to_multi_polygon().expect("area"));
        }
        let keep = sel[0].id.clone();
        self.change("Subtract", |items, _| {
            if let Some(a) = items.iter_mut().find(|a| a.id == keep) {
                a.shape = Shape::Area(acc);
            }
        });
        self.selected = vec![keep.clone()];
        Ok(keep)
    }

    /// Remove the holes from the selected areas.
    pub fn fill_holes_selected(&mut self) -> usize {
        let ids: Vec<String> = self
            .selected()
            .filter(|a| matches!(a.shape, Shape::Area(_)) && !a.locked)
            .map(|a| a.id.clone())
            .collect();
        self.change("Fill holes", |items, _| {
            for a in items.iter_mut().filter(|a| ids.contains(&a.id)) {
                if let Shape::Area(mp) = &a.shape {
                    let filled = MultiPolygon::new(
                        mp.iter()
                            .map(|p| Polygon::new(p.exterior().clone(), vec![]))
                            .collect(),
                    );
                    // Parts inside another part's hole now overlap it.
                    let mut acc = MultiPolygon::new(vec![]);
                    for p in filled {
                        acc = acc.union(&p);
                    }
                    a.shape = Shape::Area(acc);
                }
            }
        });
        ids.len()
    }

    /// Reduce vertices of the selected polygons and polylines, keeping them
    /// within `tolerance` slide pixels of the original.
    pub fn simplify_selected(&mut self, tolerance: f64) -> usize {
        let ids: Vec<String> = self
            .selected()
            .filter(|a| matches!(a.shape, Shape::Area(_) | Shape::Polyline(_)) && !a.locked)
            .map(|a| a.id.clone())
            .collect();
        self.change("Simplify", |items, _| {
            for a in items.iter_mut().filter(|a| ids.contains(&a.id)) {
                match &mut a.shape {
                    Shape::Area(mp) => *mp = mp.simplify(tolerance),
                    Shape::Polyline(p) => *p = pts_of(&ring_of(p).simplify(tolerance)),
                    _ => {}
                }
            }
        });
        ids.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set() -> Annotations {
        Annotations::new(42)
    }

    #[test]
    fn selecting_is_not_an_edit() {
        let mut a = Annotations::new(1);
        let id = a.add(Annotation::new(
            String::new(),
            Shape::Rectangle {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            },
        ));
        let (drawn, edits) = (a.generation(), a.edits());
        a.select(std::slice::from_ref(&id));
        a.toggle_selected(&id);
        a.select_all();
        a.clear_selection();
        assert!(a.generation() > drawn, "drawn again");
        assert_eq!(a.edits(), edits, "nothing to save");
    }

    #[test]
    fn ids_are_unique_uuids() {
        let mut s = set();
        let a = s.new_id();
        let b = s.new_id();
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "4");
    }

    /// Two sessions with the same seed must not name two shapes alike.
    #[test]
    fn an_id_in_use_is_never_given_again() {
        let shape = |x: f64| {
            Annotation::new(
                String::new(),
                Shape::rect_from_corners([x, 0.0], [x + 10.0, 10.0]),
            )
        };
        let mut before = set();
        before.add(shape(0.0));
        before.add(shape(20.0));
        let mut s = set();
        s.load(before.all().to_vec(), Vec::new());
        s.add(shape(40.0));
        s.add_many("Import", vec![shape(60.0), shape(80.0)], Vec::new());
        let ids: BTreeSet<&str> = s.all().iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids.len(), 5, "{ids:?}");
    }

    #[test]
    fn undo_after_absorb_reverses_only_own_changes() {
        let mut s = set();
        let r = |x: f64| Shape::rect_from_corners([x, 0.0], [x + 10.0, 10.0]);
        s.load(vec![Annotation::new("old".into(), r(50.0))], Vec::new());
        let mine = s.add(Annotation::new("mine".into(), r(0.0)));
        s.edit(&mine, "Move", |a| a.shape = r(5.0));
        // Someone else adds "new" and moves "old"; my history survives.
        let mut items = s.all().to_vec();
        items[0].shape = r(70.0);
        items.push(Annotation::new("new".into(), r(100.0)));
        s.absorb(items, Vec::new(), &["old".into()]);
        assert_eq!(s.len(), 3);
        // Undo takes back my move, then my add; their work stays.
        s.undo();
        assert_eq!(s.get(&mine).unwrap().shape, r(0.0));
        s.undo();
        assert!(s.get(&mine).is_none());
        assert_eq!(s.get("old").unwrap().shape, r(70.0), "their move stays");
        assert!(s.get("new").is_some(), "their add stays");
        assert!(!s.can_undo());
        s.redo();
        assert!(s.get(&mine).is_some());
        assert!(s.get("new").is_some());
        // A mark comes off everywhere, undo steps included.
        s.edit("new", "Mark", |a| {
            a.extra
                .insert("conflict".into(), serde_json::json!({"with": null}));
        });
        assert_eq!(s.unmark(&["new".into()], "conflict"), 1);
        s.undo();
        assert!(!s.get("new").unwrap().extra.contains_key("conflict"));
    }

    #[test]
    fn measurements_of_basic_shapes() {
        let r = Shape::rect_from_corners([10.0, 10.0], [0.0, 0.0]);
        assert_eq!(r.area(), 100.0);
        assert_eq!(r.length(), 40.0);
        let e = Shape::ellipse_from_corners([0.0, 0.0], [20.0, 20.0]);
        assert!((e.area() - std::f64::consts::PI * 100.0).abs() < 1e-9);
        let poly = e.to_multi_polygon().unwrap();
        assert!((poly.unsigned_area() - e.area()).abs() / e.area() < 0.01);
        let l = Shape::Line {
            a: [0.0, 0.0],
            b: [3.0, 4.0],
        };
        assert_eq!(l.length(), 5.0);
        let a = Annotation::new("x".into(), r);
        let m = a.measurements(Some(0.5), Some([100.0, 100.0]));
        assert_eq!(m["area_um2"], 25.0);
        assert!(m["past_edge"].is_null());
        // #1112: a fifth of it is on the slide.
        let past = Annotation::new(
            "b".into(),
            Shape::rect_from_corners([-8.0, 0.0], [2.0, 10.0]),
        );
        let m = past.measurements(Some(0.5), Some([100.0, 100.0]));
        assert_eq!((&m["area_px"], &m["area_um2"]), (&20.0.into(), &5.0.into()));
        assert_eq!(m["past_edge"], true);
    }

    #[test]
    fn selection_shapes_pick_by_centre_or_crossing() {
        let mut s = set();
        let add = |s: &mut Annotations, shape| s.add(Annotation::new(String::new(), shape));
        let inside = add(&mut s, Shape::rect_from_corners([10.0, 10.0], [30.0, 30.0]));
        // Its centre is outside the lasso, though it overlaps it.
        let straddles = add(
            &mut s,
            Shape::rect_from_corners([90.0, 10.0], [150.0, 30.0]),
        );
        let pts = add(&mut s, Shape::Points(vec![[50.0, 50.0], [60.0, 60.0]]));
        let lasso = Shape::rect_from_corners([0.0, 0.0], [100.0, 100.0]);
        assert_eq!(s.ids_in(&lasso), vec![inside.clone(), pts]);
        let line = Shape::Line {
            a: [120.0, 0.0],
            b: [120.0, 50.0],
        };
        assert_eq!(s.ids_in(&line), vec![straddles]);
    }

    #[test]
    fn hit_test_prefers_the_smaller_area() {
        let mut s = set();
        let big = s.add(Annotation::new(
            String::new(),
            Shape::rect_from_corners([0.0, 0.0], [100.0, 100.0]),
        ));
        let small = s.add(Annotation::new(
            String::new(),
            Shape::rect_from_corners([40.0, 40.0], [60.0, 60.0]),
        ));
        assert_eq!(s.hit_test([50.0, 50.0], 0.0).unwrap().id, small);
        assert_eq!(s.hit_test([10.0, 10.0], 0.0).unwrap().id, big);
        assert!(s.hit_test([200.0, 200.0], 5.0).is_none());
    }

    #[test]
    fn undo_and_redo_restore_state() {
        let mut s = set();
        let id = s.add(Annotation::new(
            String::new(),
            Shape::rect_from_corners([0.0, 0.0], [10.0, 10.0]),
        ));
        s.edit(&id, "Rename", |a| a.name = Some("A".into()));
        assert_eq!(s.get(&id).unwrap().revision, 1);
        s.remove(std::slice::from_ref(&id), false);
        assert!(s.is_empty());
        assert_eq!(s.undo().as_deref(), Some("Delete"));
        assert_eq!(s.get(&id).unwrap().name.as_deref(), Some("A"));
        assert_eq!(s.undo().as_deref(), Some("Rename"));
        assert_eq!(s.get(&id).unwrap().name, None);
        assert_eq!(s.redo().as_deref(), Some("Rename"));
        assert_eq!(s.get(&id).unwrap().name.as_deref(), Some("A"));
    }

    #[test]
    fn locked_annotations_survive_delete() {
        let mut s = set();
        let id = s.add(Annotation::new(
            String::new(),
            Shape::rect_from_corners([0.0, 0.0], [10.0, 10.0]),
        ));
        s.edit(&id, "Lock", |a| a.locked = true);
        assert_eq!(s.remove(std::slice::from_ref(&id), false), 0);
        assert_eq!(s.remove(std::slice::from_ref(&id), true), 1);
    }

    #[test]
    fn merge_subtract_and_fill_holes() {
        let mut s = set();
        let a = s.add(Annotation::new(
            String::new(),
            Shape::rect_from_corners([0.0, 0.0], [10.0, 10.0]),
        ));
        let b = s.add(Annotation::new(
            String::new(),
            Shape::rect_from_corners([5.0, 0.0], [15.0, 10.0]),
        ));
        s.select(&[a.clone(), b.clone()]);
        let m = s.merge_selected().unwrap();
        assert_eq!(m, a);
        assert_eq!(s.len(), 1);
        assert!((s.get(&a).unwrap().shape.area() - 150.0).abs() < 1e-6);

        let hole = s.add(Annotation::new(
            String::new(),
            Shape::rect_from_corners([4.0, 4.0], [6.0, 6.0]),
        ));
        s.select(&[a.clone(), hole.clone()]);
        s.subtract_selected().unwrap();
        assert!((s.get(&a).unwrap().shape.area() - 146.0).abs() < 1e-6);
        s.select(std::slice::from_ref(&a));
        assert_eq!(s.fill_holes_selected(), 1);
        assert!((s.get(&a).unwrap().shape.area() - 150.0).abs() < 1e-6);
    }

    #[test]
    fn brush_segments_union_into_one_area() {
        let seg1 = brush_segment([0.0, 0.0], [100.0, 0.0], 10.0);
        let seg2 = brush_segment([100.0, 0.0], [100.0, 100.0], 10.0);
        let mp = MultiPolygon::new(vec![seg1]).union(&seg2);
        assert_eq!(mp.0.len(), 1);
        // Two 100 x 20 strokes, overlapping near the corner, plus round caps.
        let a = mp.unsigned_area();
        assert!(a > 3900.0 && a < 4400.0, "{a}");
    }

    #[test]
    fn vertex_moves_keep_rings_closed() {
        let mut sh = Shape::polygon(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]]);
        assert_eq!(sh.vertices().len(), 3);
        sh.move_vertex(0, [-5.0, 0.0]);
        if let Shape::Area(mp) = &sh {
            let r = mp.0[0].exterior();
            assert_eq!(r.0.first(), r.0.last());
            assert_eq!(r.0[0].x, -5.0);
        }
    }
}
