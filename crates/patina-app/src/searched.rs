//! The edge of where cells were looked for, on the slide. Beyond it no cells
//! are shown because nobody looked, which is not the same as no cells (#926).

use egui::{Color32, Painter, Pos2, Stroke};
use patina_core::Detections;
use patina_core::annotation::Annotations;
use patina_core::slide_cells::searched_part;
use patina_core::viewport::{Rect, Vec2, Viewport};

/// The dashes and the gaps between them, in screen points.
const DASH: f64 = 8.0;
const GAP: f64 = 6.0;

/// The edge as last worked out, for the cells and the outlines there were.
#[derive(Default)]
pub struct Searched {
    of: Option<(u64, u64)>,
    rings: Vec<Vec<[f64; 2]>>,
    shown: bool,
}

impl Searched {
    /// See where the cells on the slide were looked for.
    pub fn look(&mut self, dets: &Detections, drawn: &Annotations, size: [f64; 2], shown: bool) {
        self.shown = shown;
        let now = (dets.generation(), drawn.edits());
        if !shown || self.of == Some(now) {
            return;
        }
        self.of = Some(now);
        let part = searched_part(dets, drawn.all(), size);
        self.rings = part
            .iter()
            .flat_map(|p| p.iter())
            .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()))
            .map(|r| r.0.iter().map(|c| [c.x, c.y]).collect())
            .collect();
    }

    /// There is an edge on the slide.
    pub fn shown(&self) -> bool {
        self.shown && !self.rings.is_empty()
    }

    pub fn paint(&self, painter: &Painter, vp: &Viewport, screen: Rect) {
        if !self.shown() {
            return;
        }
        // White on black shows on a stained slide and on a dark one.
        let under = Stroke::new(3.5, Color32::from_black_alpha(150));
        let over = Stroke::new(1.5, Color32::WHITE);
        let edge = painter.clip_rect().expand(4.0);
        let area = [edge.min, edge.max].map(|p| [f64::from(p.x), f64::from(p.y)]);
        for ring in &self.rings {
            let at = |p: &[f64; 2]| {
                let q = vp.slide_to_screen(Vec2::new(p[0], p[1]), screen);
                [q.x, q.y]
            };
            let mut along = 0.0;
            for w in ring.windows(2) {
                let (a, b) = (at(&w[0]), at(&w[1]));
                for d in dashes(a, b, along, area) {
                    let d = d.map(|p| Pos2::new(p[0] as f32, p[1] as f32));
                    painter.line_segment(d, under);
                    painter.line_segment(d, over);
                }
                along += (b[0] - a[0]).hypot(b[1] - a[1]);
            }
        }
    }
}

/// The dashes of the line from `a` to `b` that are in `area`, `along` its
/// ring. Close up a line can be far longer than the screen, so only what is
/// seen is cut up; and the dashes stay where they are as the slide moves.
fn dashes(a: [f64; 2], b: [f64; 2], along: f64, area: [[f64; 2]; 2]) -> Vec<[[f64; 2]; 2]> {
    let d = [b[0] - a[0], b[1] - a[1]];
    let len = d[0].hypot(d[1]);
    if len == 0.0 {
        return Vec::new();
    }
    // The part of it in the area, in points from `a`.
    let (mut from, mut to) = (0.0_f64, len);
    for k in 0..2 {
        let step = d[k] / len;
        if step == 0.0 {
            if a[k] < area[0][k] || a[k] > area[1][k] {
                return Vec::new();
            }
            continue;
        }
        let (p, q) = ((area[0][k] - a[k]) / step, (area[1][k] - a[k]) / step);
        from = from.max(p.min(q));
        to = to.min(p.max(q));
    }
    let point = |t: f64| [a[0] + d[0] * t / len, a[1] + d[1] * t / len];
    let mut out = Vec::new();
    let mut at = ((along + from) / (DASH + GAP)).floor() * (DASH + GAP) - along;
    while at < to {
        let (p, q) = (at.max(from), (at + DASH).min(to));
        if p < q {
            out.push([point(p), point(q)]);
        }
        at += DASH + GAP;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_seen_of_a_long_line_is_cut_into_dashes() {
        let area = [[0.0, 0.0], [140.0, 100.0]];
        let far = dashes([-1e7, 50.0], [1e7, 50.0], 0.0, area);
        assert!((10..=12).contains(&far.len()), "{}", far.len());
        assert!(far.iter().flatten().all(|p| (0.0..=140.0).contains(&p[0])));
        assert!(dashes([0.0, 200.0], [100.0, 200.0], 0.0, area).is_empty());
    }

    #[test]
    fn a_ring_goes_on_with_its_dashes_round_a_corner() {
        let area = [[0.0, 0.0], [100.0, 100.0]];
        // 4 points into a dash: the other 4 come after the corner.
        let next = dashes([4.0, 0.0], [4.0, 50.0], 4.0, area);
        assert_eq!(next[0], [[4.0, 0.0], [4.0, 4.0]]);
        assert_eq!(next[1][0], [4.0, 10.0]);
    }
}
