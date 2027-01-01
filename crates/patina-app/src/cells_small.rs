//! Cells coloured by a gene, too many on screen to outline. Each is still
//! drawn by itself, in its own shape and with the colours it has close by:
//! the picture is the one that zooming out should give, only smaller.
//!
//! The cells are drawn into square pictures about as fine as the screen,
//! kept on the graphics card, so a frame that only moves draws a few
//! rectangles. A point of the picture that several cells share has the
//! average of them, in which the cells with more of the gene count for more:
//! a plain average would lose the few cells that have it.

use std::cell::RefCell;
use std::collections::HashMap;

use eframe::egui::{self, Color32, Rect as ERect, pos2};
use patina_core::annotation::PathClass;
use patina_core::genes::ColorBy;
use patina_core::{Detections, Rect, Viewport};

use crate::analysis::{self, ClassColors, DetectionFilter, detection_sources, to_screen};

/// A dot of the pictures is half to one times this on screen, in points, or
/// half to one pixel of a coarser screen.
const DOT: f32 = 0.75;
/// Side of a picture, in dots.
const SIDE: usize = 512;
/// Dots around each picture that the next one has too, so that no seam shows.
const EDGE: usize = 1;
const FULL: usize = SIDE + 2 * EDGE;
/// Pictures drawn per frame, at most.
const PER_FRAME: usize = 4;
/// Pictures kept that are out of view (1 MB each).
const KEPT: usize = 48;
/// Sets of cells that pictures are kept of: compared panes have their own.
const MOST_SETS: usize = 3;
/// Lines that each row of dots is measured along.
const LINES: usize = 4;
/// How much a cell without the gene counts in a shared dot, against 1 more
/// for a cell with the most of it.
const LEAST_WEIGHT: f32 = 0.15;
/// How strongly cells are drawn whose fill is switched off, and those that
/// have only an outline close by.
const UNFILLED: f32 = 0.35;
const EMPTY: f32 = 0.1;

/// What the pictures were drawn from.
#[derive(Clone, PartialEq)]
struct Key {
    dets: usize,
    generation: u64,
    len: usize,
    look: u64,
}

struct Picture {
    /// None where there are no cells.
    texture: Option<egui::TextureHandle>,
    last_used: u64,
}

/// Level (the side of a dot as a power of two of slide pixels), column, row.
type At = (i32, i32, i32);

struct Set {
    ctx: egui::Context,
    key: Key,
    pictures: HashMap<At, Picture>,
    /// The level on show, until all of another one is drawn.
    level: Option<i32>,
    last_used: u64,
}

thread_local! {
    static SETS: RefCell<(u64, Vec<Set>)> = const { RefCell::new((0, Vec::new())) };
}

/// Whether these cells are drawn here; the others are a map of how close
/// together they lie ([`crate::cells_afar`]).
pub fn draws(dets: &Detections) -> bool {
    dets.colored_by().is_some() || dets.genes().is_some()
}

/// The level for a zoom, on a screen with `density` pixels to a point.
fn level_for(zoom: f64, density: f32) -> i32 {
    let dot = f64::from((1.0 / density.max(0.1)).max(DOT));
    (dot / zoom).log2().floor() as i32
}

/// How cells look: what they are coloured by and what is switched off.
pub struct Look<'a> {
    pub classes: &'a [PathClass],
    pub filter: &'a DetectionFilter,
    pub fill: bool,
    pub brightfield: bool,
}

/// What falls on each dot of a picture.
struct Dots {
    /// How much of it cells cover.
    covered: Vec<f32>,
    /// The cell that covers most of it, and how much.
    most: Vec<(f32, u32)>,
    /// For each measurement shown, the weights and the weighted places on its
    /// scale.
    places: Vec<[Vec<f32>; 2]>,
    /// How much of it cells cover that have no value.
    unknown: Vec<f32>,
}

/// Call `put(dot, share)` for every dot of a picture that `ring` covers, in
/// dots from the picture's corner.
fn cover(ring: &[[f32; 2]], crossings: &mut Vec<f32>, mut put: impl FnMut(usize, f32)) {
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for p in ring {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let size = FULL as f32;
    if ring.len() < 3 || hi[0] <= 0.0 || hi[1] <= 0.0 || lo[0] >= size || lo[1] >= size {
        return;
    }
    if (hi[0] - lo[0]).max(hi[1] - lo[1]) < 1.0 {
        // Smaller than a dot: its area, shared by the dots around its middle.
        let area = patina_core::detection::ring_area(ring) as f32;
        let mid = [0, 1].map(|k| (lo[k] + hi[k]) / 2.0 - 0.5);
        let [x, y] = mid.map(f32::floor);
        let (fx, fy) = (mid[0] - x, mid[1] - y);
        for (dx, dy, part) in [
            (0, 0, (1.0 - fx) * (1.0 - fy)),
            (1, 0, fx * (1.0 - fy)),
            (0, 1, (1.0 - fx) * fy),
            (1, 1, fx * fy),
        ] {
            let (x, y) = (x as i32 + dx, y as i32 + dy);
            let inside = 0..FULL as i32;
            if inside.contains(&x) && inside.contains(&y) {
                put(y as usize * FULL + x as usize, area * part);
            }
        }
        return;
    }
    let step = 1.0 / LINES as f32;
    let first = (lo[1].max(0.0) * LINES as f32).floor() as usize;
    let last = (hi[1].min(size) * LINES as f32).ceil() as usize;
    for line in first..last.min(FULL * LINES) {
        let y = (line as f32 + 0.5) * step;
        crossings.clear();
        let mut a = ring[ring.len() - 1];
        for &b in ring {
            if (a[1] <= y) != (b[1] <= y) {
                crossings.push(a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
            }
            a = b;
        }
        crossings.sort_unstable_by(f32::total_cmp);
        let row = line / LINES * FULL;
        for span in crossings.as_chunks::<2>().0 {
            let (from, to) = (span[0].max(0.0), span[1].min(size));
            let mut x = from;
            while x < to {
                let dot = x as usize;
                let end = ((dot + 1) as f32).min(to);
                if dot >= FULL {
                    break;
                }
                put(row + dot, (end - x) * step);
                x = (dot + 1) as f32;
            }
        }
    }
}

/// The picture at `at`; none if no cell is on it.
fn draw(
    dets: &Detections,
    look: &Look<'_>,
    sources: Option<&[String]>,
    (level, col, row): At,
) -> Option<egui::ColorImage> {
    let dot = (level as f32).exp2();
    let corner = [col, row].map(|k| (k as f32 * SIDE as f32 - EDGE as f32) * dot);
    let side = FULL as f32 * dot;
    let mut cells = dets.in_rect([corner[0], corner[1], corner[0] + side, corner[1] + side]);
    if let Some(sources) = sources {
        cells.retain(|&i| look.filter.shows(dets, sources, i));
    }
    if cells.is_empty() {
        return None;
    }
    // Groups and classes have colours that don't mix: each dot takes that of
    // the cell which covers most of it.
    let by = dets.colored_by().filter(|(by, _)| by.groups.is_empty());
    let scales: Vec<(Option<usize>, ColorBy)> = match by {
        None => Vec::new(),
        Some((by, column)) if by.with.is_empty() => vec![(Some(column), by.clone())],
        Some((by, _)) => by
            .together()
            .map(|(name, max, _)| {
                let one = ColorBy {
                    min: 0.0,
                    max,
                    ..by.clone()
                };
                (dets.column_index(name), one)
            })
            .collect(),
    };
    let zeros = || vec![0.0f32; FULL * FULL];
    let mut dots = Dots {
        covered: zeros(),
        most: if by.is_none() {
            vec![(0.0, 0); FULL * FULL]
        } else {
            Vec::new()
        },
        places: scales.iter().map(|_| [zeros(), zeros()]).collect(),
        unknown: if by.is_some() { zeros() } else { Vec::new() },
    };
    let (mut ring, mut crossings) = (Vec::new(), Vec::new());
    let mut places = Vec::new();
    for &i in &cells {
        ring.clear();
        let outline = dets.items()[i].outline();
        ring.extend(
            outline
                .iter()
                .map(|p| [(p[0] - corner[0]) / dot, (p[1] - corner[1]) / dot]),
        );
        places.clear();
        places.extend(scales.iter().map(|(column, by)| {
            let v = column.map_or(f32::NAN, |c| dets.value(i, c));
            by.place(v)
        }));
        let known = places.iter().any(Option::is_some);
        cover(&ring, &mut crossings, |at, share| {
            dots.covered[at] += share;
            if by.is_none() {
                if share > dots.most[at].0 {
                    dots.most[at] = (share, i as u32);
                }
                return;
            }
            if !known {
                dots.unknown[at] += share;
            }
            for (sums, place) in dots.places.iter_mut().zip(&places) {
                if let Some(t) = place {
                    let w = share * (LEAST_WEIGHT + t);
                    sums[0][at] += w;
                    sums[1][at] += w * t;
                }
            }
        });
    }
    let palette = ClassColors::of(dets, look.classes);
    let pixels = (0..FULL * FULL).map(|at| {
        let covered = dots.covered[at];
        if covered <= 0.0 {
            return Color32::TRANSPARENT;
        }
        let (rgb, filled) = match by {
            None => analysis::cell_look(dets, &palette, dots.most[at].1 as usize, look.brightfield),
            Some(_) if dots.unknown[at] > covered * 0.5 => analysis::uncounted_look(),
            Some((by, _)) => {
                let place = |k: usize| {
                    let [weight, sum] = &dots.places[k];
                    (weight[at] > 0.0).then(|| sum[at] / weight[at])
                };
                analysis::place_look(by, place, look.brightfield)
            }
        };
        // Close by, the outline covers a good part of a small cell, more
        // strongly than the fill.
        let strong = match (look.fill, filled > 0.0) {
            (_, false) => EMPTY,
            (true, true) => filled + (0.9 - filled).max(0.0) * 0.35,
            (false, true) => UNFILLED,
        };
        let a = (strong * covered.min(1.0) * 255.0).round() as u8;
        Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], a)
    });
    Some(egui::ColorImage::new([FULL, FULL], pixels.collect()))
}

impl Set {
    /// Draw the pictures of `level` in view, and say if any was missing.
    fn show(
        &mut self,
        painter: &egui::Painter,
        vp: &Viewport,
        screen: Rect,
        level: i32,
        opacity: f32,
        frame: u64,
    ) {
        let side = f64::from(level).exp2() * SIDE as f64;
        for at in in_view(vp, screen, level) {
            let Some(p) = self.pictures.get_mut(&at) else {
                continue;
            };
            p.last_used = frame;
            let Some(texture) = &p.texture else {
                continue;
            };
            let corner = |c: i32, r: i32| [c, r].map(|k| (f64::from(k) * side) as f32);
            let on = ERect::from_min_max(
                to_screen(vp, screen, corner(at.1, at.2)),
                to_screen(vp, screen, corner(at.1 + 1, at.2 + 1)),
            );
            let edge = EDGE as f32 / FULL as f32;
            let uv = ERect::from_min_max(pos2(edge, edge), pos2(1.0 - edge, 1.0 - edge));
            painter.image(texture.id(), on, uv, Color32::WHITE.gamma_multiply(opacity));
        }
    }
}

/// The pictures of a level that are in view, the ones in the middle first.
fn in_view(vp: &Viewport, screen: Rect, level: i32) -> Vec<At> {
    let side = f64::from(level).exp2() * SIDE as f64;
    let vis = vp.visible_slide_rect(screen);
    let of = |v: f64| (v / side).floor() as i32;
    let mid = [vp.center.x / side - 0.5, vp.center.y / side - 0.5];
    let mut all: Vec<At> = (of(vis.min.y)..=of(vis.max.y))
        .flat_map(|r| (of(vis.min.x)..=of(vis.max.x)).map(move |c| (level, c, r)))
        .collect();
    let far = |a: &At| (f64::from(a.1) - mid[0]).powi(2) + (f64::from(a.2) - mid[1]).powi(2);
    all.sort_by(|a, b| far(a).total_cmp(&far(b)));
    all
}

/// Draw the cells. Pictures that are not there yet come over the next
/// frames, for which a repaint is asked; until then the cells show as they
/// did at the zoom before.
pub fn paint(
    painter: &egui::Painter,
    dets: &Detections,
    look: &Look<'_>,
    vp: &Viewport,
    screen: Rect,
    opacity: f32,
) {
    let ctx = painter.ctx();
    let palette = ClassColors::of(dets, look.classes);
    // Classes come from the cells, so there are few of them to ask.
    let colours: Vec<[u8; 3]> = dets
        .seen_classes()
        .iter()
        .map(|c| palette.color(Some(c)))
        .collect();
    let filter = look.filter;
    let key = Key {
        dets: std::ptr::from_ref(dets) as usize,
        generation: dets.generation(),
        len: dets.len(),
        look: crate::cells_afar::hash_of(&(
            &filter.hidden_sources,
            &filter.hidden_classes,
            look.fill,
            look.brightfield,
            colours,
        )),
    };
    SETS.with_borrow_mut(|(frame, sets)| {
        *frame += 1;
        let frame = *frame;
        let same = |s: &Set| s.key.dets == key.dets && s.ctx == *ctx;
        if !sets.iter().any(same) {
            if sets.len() >= MOST_SETS {
                sets.sort_by_key(|s| s.last_used);
                sets.remove(0);
            }
            sets.push(Set {
                ctx: ctx.clone(),
                key: key.clone(),
                pictures: HashMap::new(),
                level: None,
                last_used: 0,
            });
        }
        let Some(set) = sets.iter_mut().find(|s| same(s)) else {
            return;
        };
        set.last_used = frame;
        if set.key != key {
            set.key = key;
            set.pictures.clear();
            set.level = None;
        }
        let level = level_for(vp.zoom, ctx.pixels_per_point());
        let want = in_view(vp, screen, level);
        let sources = (!filter.is_empty()).then(|| detection_sources(dets));
        let missing: Vec<At> = want
            .iter()
            .filter(|at| !set.pictures.contains_key(at))
            .copied()
            .collect();
        for &at in missing.iter().take(PER_FRAME) {
            let texture = draw(dets, look, sources.as_deref(), at)
                .map(|image| ctx.load_texture("cells-small", image, egui::TextureOptions::LINEAR));
            let p = Picture {
                texture,
                last_used: frame,
            };
            set.pictures.insert(at, p);
        }
        if missing.len() <= PER_FRAME || set.level.is_none() {
            set.level = Some(level);
        }
        if missing.len() > PER_FRAME {
            ctx.request_repaint();
        }
        let shown = set.level.unwrap_or(level);
        set.show(painter, vp, screen, shown, opacity, frame);
        // Free the ones not seen for longest.
        let mut old: Vec<(u64, At)> = set
            .pictures
            .iter()
            .filter(|(at, p)| p.last_used != frame && at.0 != level)
            .chain(
                set.pictures
                    .iter()
                    .filter(|(at, p)| p.last_used != frame && at.0 == level && !want.contains(at)),
            )
            .map(|(at, p)| (p.last_used, *at))
            .collect();
        old.sort_unstable();
        for (_, at) in old.iter().take(old.len().saturating_sub(KEPT)) {
            set.pictures.remove(at);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPCAM: &str = "Gene: EPCAM";

    /// Square cells, `side` wide, edge to edge in rows of `across`, with
    /// what `value` says of each.
    fn cells(n: usize, across: usize, side: f32, value: impl Fn(usize) -> Vec<f32>) -> Detections {
        let rows = (0..n).map(|i| {
            let [x, y] = [i % across, i / across].map(|k| k as f32 * side);
            let cell = patina_api::Detection {
                nucleus: [[0.0, 0.0], [side, 0.0], [side, side], [0.0, side]]
                    .map(|[a, b]| [x + a, y + b])
                    .to_vec(),
                ..Default::default()
            };
            (cell, value(i))
        });
        let genes = [EPCAM, "Gene: PTPRC"].map(str::to_owned);
        let mut d = Detections::new();
        let rows: Vec<_> = rows.collect();
        d.append(&genes[..rows[0].1.len()], rows);
        d
    }

    fn picture(dets: &Detections, brightfield: bool, level: i32) -> egui::ColorImage {
        let filter = DetectionFilter::default();
        let look = Look {
            classes: &[],
            filter: &filter,
            fill: true,
            brightfield,
        };
        draw(dets, &look, None, (level, 0, 0)).unwrap()
    }

    /// The colour at a place on the slide, in the first picture of a level.
    fn at(image: &egui::ColorImage, level: i32, p: [f32; 2]) -> [u8; 4] {
        let [x, y] = p.map(|v| (v / (level as f32).exp2()) as usize + EDGE);
        image.pixels[y * FULL + x].to_srgba_unmultiplied()
    }

    /// Two colours, but for what transparency rounds away.
    fn near(a: [u8; 4], b: [u8; 3]) -> bool {
        (0..3).all(|k| a[k].abs_diff(b[k]) < 4)
    }

    #[test]
    fn a_shape_covers_its_area() {
        let total = |ring: &[[f32; 2]]| {
            let (mut sum, mut most) = (0.0, 0.0f32);
            cover(ring, &mut Vec::new(), |_, share| {
                sum += share;
                most = most.max(share);
            });
            assert!(most <= 1.0);
            sum
        };
        for (ring, area) in [
            (vec![[2.0, 2.0], [7.5, 2.0], [7.5, 6.0], [2.0, 6.0]], 22.0),
            (vec![[2.0, 2.0], [10.0, 2.0], [2.0, 10.0]], 32.0),
            (vec![[2.2, 2.2], [2.7, 2.2], [2.7, 2.7], [2.2, 2.7]], 0.25),
            // Half of it is on the next picture.
            (vec![[-4.0, 2.0], [4.0, 2.0], [4.0, 6.0], [-4.0, 6.0]], 16.0),
            (vec![[-9.0, 2.0], [-4.0, 2.0], [-4.0, 6.0]], 0.0),
        ] {
            let got = total(&ring);
            assert!((got - area).abs() < 0.3, "{got} for {area}: {ring:?}");
        }
    }

    /// Zoomed out, a cell keeps its edge and the colour it has close by: it
    /// is not spread over the cells around it.
    #[test]
    fn a_cell_keeps_its_edge_and_its_colour() {
        let mut dets = cells(1600, 40, 8.0, |i| vec![if i == 820 { 9.0 } else { 0.0 }]);
        dets.color_by(Some(EPCAM), Some(0.0), Some(9.0)).unwrap();
        let palette = ClassColors::of(&dets, &[]);
        let close = |i: usize| analysis::cell_look(&dets, &palette, i, false).0;
        // Two dots to a cell.
        let image = picture(&dets, false, 2);
        let middle = [20.0 * 8.0 + 2.0, 20.0 * 8.0 + 2.0];
        assert!(near(at(&image, 2, middle), close(820)));
        for next in [-8.0, 8.0] {
            assert!(near(at(&image, 2, [middle[0] + next, middle[1]]), close(0)));
        }
    }

    /// Sixteen cells to a dot, one of them with the gene.
    #[test]
    fn a_cell_with_the_gene_is_not_lost_among_others() {
        let mut dets = cells(6400, 80, 1.0, |i| {
            let (x, y) = (i % 80, i / 80);
            vec![if x < 40 && x % 4 == 1 && y % 4 == 1 {
                9.0
            } else {
                0.0
            }]
        });
        dets.color_by(Some(EPCAM), Some(0.0), Some(9.0)).unwrap();
        let image = picture(&dets, false, 2);
        let [with, without] = [20.0, 60.0].map(|x| at(&image, 2, [x, 20.0]));
        assert!(near(without, crate::explore_ui::viridis(0.0)));
        // 1/16 of the scale is what a plain average would give.
        let plain = crate::explore_ui::viridis(1.0 / 16.0);
        assert!(with[1] > plain[1] + 40, "{with:?} against {plain:?}");
    }

    #[test]
    fn several_genes_keep_their_own_colours() {
        let mut dets = cells(1600, 40, 8.0, |i| {
            let left = i % 40 < 20;
            vec![if left { 9.0 } else { 0.0 }, if left { 0.0 } else { 9.0 }]
        });
        let genes = [EPCAM, "Gene: PTPRC"].map(str::to_owned);
        dets.color_by_genes(&genes, None).unwrap();
        for level in [2, 4] {
            let image = picture(&dets, false, level);
            for (x, want) in [(80.0, 0), (240.0, 1)] {
                let got = at(&image, level, [x, 100.0]);
                assert!(near(got, crate::genes::GENE_COLORS[want]), "{got:?}");
            }
        }
    }

    /// On H&E the tissue shows where no cell has the gene.
    #[test]
    fn on_brightfield_cells_without_the_gene_are_faint() {
        let mut dets = cells(1600, 40, 8.0, |i| vec![if i % 40 < 20 { 9.0 } else { 0.0 }]);
        dets.color_by(Some(EPCAM), None, None).unwrap();
        let image = picture(&dets, true, 2);
        let [with, without] = [80.0, 240.0].map(|x| at(&image, 2, [x, 100.0])[3]);
        assert!(with > 180 && without < 40, "{with} {without}");
    }

    #[test]
    fn a_dot_has_the_colour_of_one_group() {
        use patina_core::spatial::groups;
        let mut dets = cells(1600, 40, 8.0, |i| vec![if i % 40 < 20 { 9.0 } else { 0.0 }]);
        let classes = (0..1600).map(|i| Some(if i % 40 < 20 { "A" } else { "B" }.to_owned()));
        dets.set_classes(classes.collect());
        let two = groups::Settings {
            near: 4,
            groups: 2,
            ..Default::default()
        };
        let found = groups::group(&dets, &[], None, &two).unwrap();
        let colours: Vec<[u8; 3]> = found.0.groups.iter().map(|g| g.color).collect();
        groups::keep(&mut dets, found);
        let image = picture(&dets, false, 4);
        for x in [40.0, 152.0, 168.0, 280.0] {
            let got = at(&image, 4, [x, 100.0]);
            assert!(colours.iter().any(|c| near(got, *c)), "{got:?}");
        }
    }

    fn frame(ctx: &egui::Context, dets: &Detections, zoom: f64) -> usize {
        let vp = Viewport {
            center: patina_core::Vec2::new(4000.0, 4000.0),
            zoom,
        };
        let screen = Rect::from_min_max(
            patina_core::Vec2::new(0.0, 0.0),
            patina_core::Vec2::new(800.0, 800.0),
        );
        let filter = DetectionFilter::default();
        let look = Look {
            classes: &[],
            filter: &filter,
            fill: true,
            brightfield: false,
        };
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let painter = ui.ctx().layer_painter(egui::LayerId::background());
            paint(&painter, dets, &look, &vp, screen, 1.0);
        });
        let textures = &out.textures_delta.set;
        let fonts = egui::TextureId::default();
        let new = textures.iter().filter(|(id, _)| **id != fonts).count();
        out.textures_delta.clear();
        new
    }

    #[test]
    fn pictures_are_drawn_once_and_a_few_to_a_frame() {
        let mut dets = cells(10_000, 100, 80.0, |_| vec![1.0]);
        dets.color_by(Some(EPCAM), None, None).unwrap();
        let ctx = egui::Context::default();
        let mut new: Vec<usize> = (0..8).map(|_| frame(&ctx, &dets, 0.13)).collect();
        assert!(new.iter().all(|n| *n <= PER_FRAME), "{new:?}");
        assert!(new.iter().sum::<usize>() > PER_FRAME, "{new:?}");
        assert_eq!(new.pop(), Some(0), "drawn again with nothing changed");
        // Another scale is another picture.
        dets.color_by(Some(EPCAM), Some(0.0), Some(2.0)).unwrap();
        assert!(frame(&ctx, &dets, 0.13) > 0);
    }

    #[test]
    fn dots_are_about_as_fine_as_the_screen() {
        for (density, lo, hi) in [(1.0, 0.5, 1.0), (2.0, 0.375, 0.75), (3.0, 0.375, 0.75)] {
            for zoom in [0.008, 0.0125, 0.03, 0.044, 0.1] {
                let dot = f64::from(level_for(zoom, density)).exp2() * zoom;
                assert!((lo..=hi).contains(&dot), "{dot} at {zoom}, {density}");
            }
        }
    }
}
