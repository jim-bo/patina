//! Single transcripts of a Xenium run as points on its image. They are read
//! from the run's folder when a gene is chosen and only drawn, never kept
//! with the project: they are not cells, and there can be millions.
//!
//! The file is read by [`patina_analysis::xenium`].

use egui::{Color32, Pos2};
use patina_analysis::xenium::{Folder, Transcripts as Found};
use patina_api::json;
use patina_core::{Rect, Vec2, Viewport};
use serde_json::Value;

use crate::genes::{POINT_COLORS, PointCard, PointRow, mark};
use crate::trident::Key;

/// The finest squares that points are thinned by: 1/8 pixel, which keeps
/// every point.
const FINEST: i32 = -3;
/// With more points than this on screen, they have no dark edge.
const EDGES: usize = 20_000;

/// A point for each square of a slide that has any, in the order of the
/// squares. Drawing one mark a square looks the same as drawing all of
/// them, and takes no longer for millions.
struct Thinned {
    level: i32,
    points: Vec<(u64, [f32; 2])>,
}

/// Squares are sorted by the block of 64 x 64 they are in, so that those in
/// view are next to each other.
fn place(p: [f32; 2], level: i32) -> u64 {
    let side = 2f64.powi(level);
    let [x, y] = p.map(|v| (f64::from(v.max(0.0)) / side) as u64);
    (block(x >> 6, y >> 6) << 12) | ((y & 63) << 6) | (x & 63)
}

fn block(x: u64, y: u64) -> u64 {
    (y << 26) | x.min((1 << 26) - 1)
}

impl Thinned {
    fn new(points: &[[f32; 2]], level: i32) -> Self {
        let mut points: Vec<_> = points.iter().map(|&p| (place(p, level), p)).collect();
        points.sort_unstable_by_key(|p| p.0);
        if level > FINEST {
            points.dedup_by_key(|p| p.0);
        }
        Self { level, points }
    }

    /// The points in `[x0, y0, x1, y1]`, and some around it.
    fn within(&self, rect: [f64; 4]) -> impl Iterator<Item = [f32; 2]> {
        let side = 64.0 * 2f64.powi(self.level);
        let [x0, y0, x1, y1] = rect.map(|v| (v.max(0.0) / side) as u64);
        (y0..=y1).flat_map(move |y| {
            let at = |b: u64| self.points.partition_point(|p| p.0 >> 12 < b);
            let row = &self.points[at(block(x0, y))..at(block(x1, y) + 1)];
            row.iter().map(|p| p.1)
        })
    }
}

struct Gene {
    name: String,
    /// Which colour and shape it has.
    look: usize,
    on: bool,
    /// None while it is being read.
    found: Option<Found>,
    drawn: Option<Thinned>,
}

type Job = crate::loader::Job<Result<Vec<Found>, String>>;

/// The genes whose transcripts are shown on the open slide.
#[derive(Default)]
pub struct Shown {
    slide: Option<Key>,
    genes: Vec<Gene>,
    job: Option<Job>,
    problem: Option<String>,
}

impl Shown {
    /// Forget them when another slide is opened.
    pub fn follow(&mut self, slide: Option<Key>) {
        if self.slide != slide {
            *self = Self {
                slide,
                ..Self::default()
            };
        }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Show these genes and no others.
    pub fn choose(&mut self, names: Vec<String>, run: &Folder, ctx: &egui::Context) {
        self.problem = None;
        self.genes.retain(|g| names.contains(&g.name));
        for name in names {
            if self.genes.iter().any(|g| g.name == name) {
                continue;
            }
            let free = (0..).find(|k| self.genes.iter().all(|g| g.look != *k));
            self.genes.push(Gene {
                name,
                look: free.unwrap_or_default(),
                on: true,
                found: None,
                drawn: None,
            });
        }
        self.read(run, ctx);
    }

    pub fn hide(&mut self, names: &[String]) {
        for g in &mut self.genes {
            g.on = !names.contains(&g.name);
        }
    }

    /// Start reading the genes that have not been, unless some are.
    fn read(&mut self, run: &Folder, ctx: &egui::Context) {
        let missing = self.genes.iter().filter(|g| g.found.is_none());
        let missing: Vec<String> = missing.map(|g| g.name.clone()).collect();
        if self.job.is_none() && !missing.is_empty() {
            let run = run.clone();
            let job = Job::spawn(ctx, move || run.transcripts(&missing));
            self.job = Some(job);
        }
    }

    /// Take in what has been read; the reason, if it could not be.
    pub fn poll(&mut self, run: Option<&Folder>, ctx: &egui::Context) -> Option<String> {
        let done = self.job.as_mut()?.take();
        let Some(done) = done else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return None;
        };
        self.job = None;
        match done {
            Ok(all) => {
                for f in all {
                    if let Some(g) = self.genes.iter_mut().find(|g| g.name == f.gene) {
                        g.found = Some(f);
                    }
                }
                // More may have been chosen since.
                if let Some(run) = run {
                    self.read(run, ctx);
                }
                None
            }
            Err(e) => {
                self.genes.retain(|g| g.found.is_some());
                self.problem = Some(e.clone());
                Some(e)
            }
        }
    }

    pub fn status(&self) -> Value {
        let genes = self.genes.iter().map(|g| {
            let [r, gr, b] = POINT_COLORS[g.look % POINT_COLORS.len()];
            let mut v = json!({
                "gene": g.name, "visible": g.on, "color": format!("#{r:02x}{gr:02x}{b:02x}"),
            });
            if let Some(f) = &g.found {
                v["transcripts"] = json!(f.points.len());
                v["in_cells"] = json!(f.in_cells);
                v["low_quality_left_out"] = json!(f.left_out);
            }
            v
        });
        let state = match (&self.job, &self.problem) {
            (Some(_), _) => "running",
            (None, Some(_)) => "failed",
            _ => "done",
        };
        json!({ "state": state, "error": self.problem, "genes": genes.collect::<Vec<_>>() })
    }

    pub fn card(&self) -> PointCard {
        let row = |g: &Gene| PointRow {
            gene: g.name.clone(),
            look: g.look,
            on: g.on,
            count: g.found.as_ref().map(|f| f.points.len()),
            in_cells: g.found.as_ref().map_or(0, |f| f.in_cells),
            left_out: g.found.as_ref().map_or(0, |f| f.left_out),
        };
        PointCard {
            rows: self.genes.iter().map(row).collect(),
        }
    }

    /// Draw the points in view, the most common gene undermost.
    pub fn paint(&mut self, painter: &egui::Painter, vp: &Viewport, screen: Rect) {
        let count = |g: &Gene| g.found.as_ref().map_or(0, |f| f.points.len());
        let mut genes: Vec<&mut Gene> = self.genes.iter_mut().filter(|g| g.on).collect();
        genes.sort_by_key(|g| std::cmp::Reverse(count(g)));
        // Across, in points: larger the closer one looks.
        let size = (vp.zoom * 8.0).clamp(3.0, 7.0);
        let level = (size / vp.zoom).log2().floor() as i32;
        let level = level.max(FINEST);
        let vis = vp.visible_slide_rect(screen);
        let rect = [vis.min.x, vis.min.y, vis.max.x, vis.max.y];
        for g in genes {
            let Some(found) = &g.found else { continue };
            if g.drawn.as_ref().is_none_or(|d| d.level != level) {
                g.drawn = Some(Thinned::new(&found.points, level));
            }
            let drawn = g.drawn.as_ref().expect("just made");
            let at: Vec<Pos2> = drawn
                .within(rect)
                .map(|[x, y]| {
                    let p = vp.slide_to_screen(Vec2::new(f64::from(x), f64::from(y)), screen);
                    Pos2::new(p.x as f32, p.y as f32)
                })
                .collect();
            let mut mesh = egui::Mesh::default();
            let r = size as f32 / 2.0;
            for &p in &at {
                if at.len() <= EDGES && r > 2.0 {
                    mark(
                        &mut mesh,
                        p,
                        r + 1.0,
                        g.look,
                        Color32::from_black_alpha(200),
                    );
                }
                let [red, green, blue] = POINT_COLORS[g.look % POINT_COLORS.len()];
                mark(&mut mesh, p, r, g.look, Color32::from_rgb(red, green, blue));
            }
            painter.add(mesh);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinning_keeps_one_point_a_square_and_finds_those_in_view() {
        let points: Vec<[f32; 2]> = (0..20_000)
            .map(|i| [(i % 200) as f32 * 7.3, (i / 200) as f32 * 11.7])
            .collect();
        let inside =
            |p: &[f32; 2]| (300.0..700.0).contains(&p[0]) && (200.0..420.0).contains(&p[1]);
        let view = [300.0, 200.0, 700.0, 420.0];
        // Close by, every point, also two in one place.
        let mut twice = points.clone();
        twice.extend(&points);
        let all = Thinned::new(&twice, FINEST);
        let seen = all.within(view).filter(inside).count();
        assert_eq!(seen, 2 * points.iter().filter(|p| inside(p)).count());
        // From afar, one for every square of 32 pixels that has any.
        let far = Thinned::new(&points, 5);
        let square = |p: &[f32; 2]| p.map(|v| (v / 32.0) as u32);
        let squares = |p: Vec<[f32; 2]>| {
            let mut s: Vec<_> = p.iter().map(square).collect();
            s.sort_unstable();
            s
        };
        let mut want = squares(points);
        want.dedup();
        assert_eq!(
            squares(far.within([0.0, 0.0, 2000.0, 2000.0]).collect()),
            want
        );
    }
}
