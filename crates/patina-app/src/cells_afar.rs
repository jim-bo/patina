//! Cells seen from afar. With too many on screen to outline, they are drawn
//! as a smooth map: where they lie close together it is strong, and it
//! fades out at the edge of the tissue. Its colour is that of the cells
//! there, or, when they are coloured by a measurement, that of their
//! average. A gene's averages are far below what a single cell can hold, so
//! they have a scale of their own, which the key on the image shows.
//!
//! The map is counted once for the whole slide and kept as a small picture,
//! so a frame draws one rectangle, however many cells there are.

use std::sync::{Arc, Mutex};

use eframe::egui::{self, Color32, Rect as ERect};
use patina_core::annotation::PathClass;
use patina_core::{Detections, Rect, Viewport};

use crate::analysis::{ClassColors, DetectionFilter, UNTYPED_COLOR, detection_sources, to_screen};

/// Smallest side of a square the cells are counted into, in points. Squares
/// are 1-2 times this, as their side in slide pixels is a power of two.
const SQUARE: f32 = 3.0;
/// Most squares along one side of the map, so that every graphics card
/// takes it as a texture; larger squares are used where that is too few.
const MOST_SQUARES: usize = 2048;
/// Empty squares around the cells, for the map to fade out in.
const MARGIN: i32 = 3;
/// Maps kept, one per square size, so zooming back and forth does not count
/// the cells again.
const KEPT: usize = 4;
/// How each square is spread over its neighbours: a bell curve one square
/// wide.
const SPREAD: [f32; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];

/// A gene's scale ends here at the least: one transcript for every two
/// cells. A gene that is hardly there stays dark.
const LEAST_TOP: f32 = 0.5;
/// The neighbourhood that a gene's scale is taken from holds about this many
/// cells, whatever the zoom, so the scale stays the same while zooming.
const NEIGHBOURS: usize = 30;

/// What a map was counted from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Key {
    /// The detections (their address, generation and count).
    dets: usize,
    generation: u64,
    len: usize,
    /// The filter and the class colours, hashed.
    filter: u64,
    colours: u64,
    /// The least side of a square, as a power of two of slide pixels.
    side_log2: i32,
}

struct Map {
    key: Key,
    /// Side of a square, in slide pixels.
    side: f32,
    /// The top left corner, in slide pixels.
    origin: [f32; 2],
    image: Arc<egui::ColorImage>,
    /// The averages at the bright end, for cells coloured by a gene or by
    /// several; none for others.
    tops: Vec<f32>,
    /// The classes the cells have, to notice a colour change.
    classes: Vec<Option<String>>,
    /// The picture on the graphics card, and whose card that is.
    texture: Mutex<Option<(egui::Context, egui::TextureHandle)>>,
}

thread_local! {
    static MAPS: std::cell::RefCell<Vec<Arc<Map>>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn hash_of(v: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// The colours the classes in `names` are drawn in, hashed.
fn colours_hash(dets: &Detections, classes: &[PathClass], names: &[Option<String>]) -> u64 {
    let palette = crate::analysis::ClassColors::of(dets, classes);
    let cs: Vec<[u8; 3]> = names.iter().map(|c| palette.color(c.as_deref())).collect();
    hash_of(&cs)
}

/// `values` on a grid `w` wide, each spread over its neighbours.
fn spread(values: &[f32], w: usize) -> Vec<f32> {
    let h = values.len() / w;
    let along = |from: &[f32], at: usize, k: usize, n: usize, step: usize| -> f32 {
        SPREAD
            .iter()
            .enumerate()
            .filter(|(i, _)| (2..n + 2).contains(&(k + i)))
            .map(|(i, s)| s * from[at + i * step - 2 * step])
            .sum()
    };
    let rows: Vec<f32> = (0..values.len())
        .map(|at| along(values, at, at % w, w, 1))
        .collect();
    (0..values.len())
        .map(|at| along(&rows, at, at / w, h, w))
        .collect()
}

/// The value that the share `q` of `values` is below.
fn quantile(mut values: Vec<f32>, q: f32) -> Option<f32> {
    let at = ((values.len().checked_sub(1)?) as f32 * q).round() as usize;
    Some(*values.select_nth_unstable_by(at, f32::total_cmp).1)
}

/// The square of the slide, side `side`, that a cell lies in.
fn square_of(dets: &Detections, i: usize, side: f32) -> [i32; 2] {
    dets.centroid(i).map(|v| (v / side).floor() as i32)
}

/// Side of the squares that hold [`NEIGHBOURS`] of the cells `shown` on
/// average, leaving out empty ones. They lie between `lo` and `hi`.
fn neighbourhood(dets: &Detections, shown: &[usize], lo: [f32; 2], hi: [f32; 2]) -> f32 {
    let area = (hi[0] - lo[0]).max(1.0) * (hi[1] - lo[1]).max(1.0);
    // Empty glass counts in this one, so the answer is at most this.
    let most = (area / shown.len() as f32 * NEIGHBOURS as f32).sqrt();
    let mut side = (most.log2().ceil() - 3.0).exp2();
    loop {
        let filled: std::collections::HashSet<[i32; 2]> =
            shown.iter().map(|&i| square_of(dets, i, side)).collect();
        if filled.len() <= 4 || shown.len() >= NEIGHBOURS * filled.len() {
            return side;
        }
        side *= 2.0;
    }
}

/// The average at the bright end of a gene's scale: only one neighbourhood
/// in a hundred has more.
fn scale_top(dets: &Detections, shown: &[usize], column: usize, side: f32) -> f32 {
    let mut places: std::collections::HashMap<[i32; 2], [f32; 2]> = Default::default();
    for &i in shown {
        let v = dets.value(i, column);
        if v.is_finite() {
            let [n, sum] = places.entry(square_of(dets, i, side)).or_default();
            *n += 1.0;
            *sum += v;
        }
    }
    let usual = quantile(places.values().map(|p| p[0]).collect(), 0.5).unwrap_or(1.0);
    let means = places.values().filter(|p| p[0] >= usual * 0.5);
    let top = quantile(means.map(|[n, sum]| sum / n).collect(), 0.99);
    top.unwrap_or(0.0).max(LEAST_TOP)
}

/// The cells shown, counted into squares.
struct Counted {
    w: usize,
    /// Cells in each square.
    n: Vec<f32>,
    /// Cells in each square by group, those in none first. Empty when the
    /// cells are not coloured by group.
    groups: Vec<Vec<f32>>,
    /// Their summed colour, by class.
    rgb: Option<[Vec<f32>; 3]>,
    /// For each measurement shown, how many of them have a value, and the
    /// values' sum.
    values: Vec<[Vec<f32>; 2]>,
}

impl Map {
    /// Count the shown cells; `None` if there are none.
    fn build(
        dets: &Detections,
        classes: &[PathClass],
        filter: &DetectionFilter,
        mut key: Key,
    ) -> Option<Self> {
        let sources = if filter.is_empty() {
            Vec::new()
        } else {
            detection_sources(dets)
        };
        let shown: Vec<usize> = (0..dets.len())
            .filter(|&i| filter.shows(dets, &sources, i))
            .collect();
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for &i in &shown {
            let p = dets.centroid(i);
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        if shown.is_empty() {
            return None;
        }
        let mut side = (key.side_log2 as f32).exp2();
        // Groups have colours and no average.
        let grouped = dets.colored_by().filter(|(by, _)| !by.groups.is_empty());
        let scaled = dets.colored_by().filter(|_| grouped.is_none());
        let columns: Vec<usize> = scaled.map_or_else(Vec::new, |(by, column)| {
            let more = by.with.iter().filter_map(|g| dets.column_index(&g.column));
            std::iter::once(column).chain(more).collect()
        });
        let gene = dets
            .colored_by()
            .is_some_and(|(by, _)| patina_core::genes::is_counts(&by.column));
        // Never averages over so few cells that chance decides: the bell
        // curve takes in about as many as set the scale.
        let mut tops = Vec::new();
        if gene {
            let around = neighbourhood(dets, &shown, lo, hi);
            side = side.max(around / 4.0);
            let top = |c: &usize| scale_top(dets, &shown, *c, around);
            tops = columns.iter().map(top).collect();
            // With others beside it, a gene that is thin everywhere must not
            // fill the section with its colour: a place has the full colour
            // only where the average cell is halfway to it.
            if let Some((by, _)) = dets.colored_by() {
                for (top, (_, max, _)) in tops.iter_mut().zip(by.together()) {
                    *top = top.max(max * 0.5);
                }
            }
        }
        let cell = |v: f32, side: f32| (v / side).floor() as i32;
        let across =
            |k: usize, side: f32| (cell(hi[k], side) - cell(lo[k], side) + 1 + 2 * MARGIN) as usize;
        while across(0, side).max(across(1, side)) > MOST_SQUARES {
            side *= 2.0;
        }
        let (w, h) = (across(0, side), across(1, side));
        let first = [cell(lo[0], side) - MARGIN, cell(lo[1], side) - MARGIN];
        let zeros = || vec![0.0f32; w * h];
        let mut c = Counted {
            w,
            n: zeros(),
            groups: grouped.map_or_else(Vec::new, |(by, _)| {
                (0..=by.groups.len()).map(|_| zeros()).collect()
            }),
            rgb: (columns.is_empty() && grouped.is_none()).then(|| [zeros(), zeros(), zeros()]),
            values: columns.iter().map(|_| [zeros(), zeros()]).collect(),
        };
        let palette = ClassColors::of(dets, classes);
        // Cells of one class tend to come together, so its colour is
        // looked up once and its name kept for colour-change checks.
        let mut colours: std::collections::HashMap<Option<&str>, [u8; 3]> = Default::default();
        for &i in &shown {
            let p = dets.centroid(i);
            let at =
                (cell(p[1], side) - first[1]) as usize * w + (cell(p[0], side) - first[0]) as usize;
            c.n[at] += 1.0;
            let class = dets.items()[i].class.as_deref();
            let colour = *colours.entry(class).or_insert_with(|| palette.color(class));
            if let Some((_, column)) = grouped {
                // Those in no group come first.
                let v = dets.value(i, column);
                let g = if v.is_finite() { v as usize } else { 0 };
                if let Some(n) = c.groups.get_mut(g) {
                    n[at] += 1.0;
                }
            }
            if let Some(rgb) = &mut c.rgb {
                for k in 0..3 {
                    rgb[k][at] += f32::from(colour[k]);
                }
            }
            for ([count, sum], column) in c.values.iter_mut().zip(&columns) {
                let v = dets.value(i, *column);
                if v.is_finite() {
                    count[at] += 1.0;
                    sum[at] += v;
                }
            }
        }
        let pixels = c.paint(dets, &tops);
        let mut names: Vec<Option<String>> = colours.keys().map(|c| c.map(str::to_owned)).collect();
        names.sort();
        key.colours = colours_hash(dets, classes, &names);
        Some(Self {
            key,
            side,
            origin: first.map(|v| v as f32 * side),
            image: Arc::new(egui::ColorImage::new([w, h], pixels)),
            tops,
            classes: names,
            texture: Mutex::new(None),
        })
    }

    /// Draw it where it lies on the slide.
    fn draw(&self, painter: &egui::Painter, vp: &Viewport, screen: Rect, opacity: f32) {
        let ctx = painter.ctx();
        let mut kept = self.texture.lock().unwrap_or_else(|e| e.into_inner());
        let texture = match &*kept {
            Some((of, t)) if of == ctx => t.id(),
            _ => {
                let options = egui::TextureOptions::LINEAR;
                let t = ctx.load_texture("cells-afar", self.image.clone(), options);
                let id = t.id();
                *kept = Some((ctx.clone(), t));
                id
            }
        };
        let [x, y] = self.origin;
        let [w, h] = self.image.size.map(|n| n as f32 * self.side);
        let at = ERect::from_min_max(
            to_screen(vp, screen, [x, y]),
            to_screen(vp, screen, [x + w, y + h]),
        );
        let uv = ERect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        painter.image(texture, at, uv, Color32::WHITE.gamma_multiply(opacity));
    }
}

impl Counted {
    /// Each square's colour. `tops` are the bright ends of genes' scales.
    fn paint(&self, dets: &Detections, tops: &[f32]) -> Vec<Color32> {
        let n = spread(&self.n, self.w);
        // One cell by itself peaks at this.
        let single = SPREAD[2] * SPREAD[2];
        let alone = |n: f32| (n / single).min(1.0);
        let pixel = |[r, g, b]: [u8; 3], a: f32| {
            Color32::from_rgba_unmultiplied(r, g, b, (a * 255.0).round() as u8)
        };
        if let Some(rgb) = &self.rgb {
            let rgb = [0, 1, 2].map(|k| spread(&rgb[k], self.w));
            let max = n.iter().copied().fold(0.0, f32::max);
            let colour = |at: usize| {
                if n[at] <= 0.0 {
                    return Color32::TRANSPARENT;
                }
                // Square root, so sparse areas still show against dense ones.
                let a = (0.1 + 0.45 * (n[at] / max).sqrt()) * alone(n[at]);
                pixel([0, 1, 2].map(|k| (rgb[k][at] / n[at]).round() as u8), a)
            };
            return (0..n.len()).map(colour).collect();
        }
        // A place has the colour of the group that most of its cells are in:
        // mixed colours would be of no group at all.
        if let Some((by, _)) = dets.colored_by().filter(|_| !self.groups.is_empty()) {
            let groups: Vec<Vec<f32>> = self.groups.iter().map(|g| spread(g, self.w)).collect();
            let peopled = (0..n.len()).filter(|at| self.n[*at] > 0.0);
            let usual = quantile(peopled.map(|at| n[at]).collect(), 0.5);
            let enough = usual.unwrap_or(1.0) * 0.5;
            let colour = |at: usize| {
                if n[at] <= 0.0 {
                    return Color32::TRANSPARENT;
                }
                let most =
                    (0..groups.len()).max_by(|a, b| groups[*a][at].total_cmp(&groups[*b][at]));
                let sure = (n[at] / enough).min(1.0).max(0.2 * alone(n[at]));
                match most.and_then(|g| by.group(g as f32)) {
                    Some(c) => pixel(c, 0.75 * sure),
                    None => pixel(UNTYPED_COLOR, 0.15 * sure),
                }
            };
            return (0..n.len()).map(colour).collect();
        }
        let Some((by, _)) = dets.colored_by().filter(|_| !self.values.is_empty()) else {
            return vec![Color32::TRANSPARENT; n.len()];
        };
        let spreads = |[count, sum]: &[Vec<f32>; 2]| [spread(count, self.w), spread(sum, self.w)];
        let values: Vec<[Vec<f32>; 2]> = self.values.iter().map(spreads).collect();
        // A place with far fewer cells than most says little: it is drawn
        // faint, and one rich cell in it doesn't make it bright.
        let peopled = |at: &usize| self.n[*at] > 0.0;
        let usual = quantile((0..n.len()).filter(peopled).map(|at| n[at]).collect(), 0.5);
        let enough = usual.unwrap_or(1.0) * 0.5;
        let least = if tops.is_empty() { 0.0 } else { enough };
        let mean = |k: usize, at: usize| {
            let [count, sum] = &values[k];
            (count[at] > 0.0).then(|| sum[at] / count[at].max(least))
        };
        let colors: Vec<usize> = by.together().map(|g| g.2).collect();
        let mut by = by.clone();
        if let Some(top) = tops.first() {
            (by.min, by.max) = (0.0, *top);
        }
        let colour = |at: usize| {
            if n[at] <= 0.0 {
                return Color32::TRANSPARENT;
            }
            let sure = (n[at] / enough).min(1.0).max(0.2 * alone(n[at]));
            if !colors.is_empty() && mean(0, at).is_some() {
                let place = |k: usize| mean(k, at).map(|v| (v / tops[k]).clamp(0.0, 1.0));
                let places = (0..values.len()).filter_map(|k| Some((place(k)?, colors[k])));
                let (rgb, most) = crate::genes::together(places);
                return pixel(rgb, (0.75 + 0.2 * most) * sure);
            }
            match mean(0, at).and_then(|v| by.place(v)) {
                Some(t) => pixel(crate::explore_ui::viridis(t), (0.7 + 0.2 * t) * sure),
                None => pixel(UNTYPED_COLOR, 0.15 * sure),
            }
        };
        (0..n.len()).map(colour).collect()
    }
}

/// The map for these cells, filter and square size: the one kept from an
/// earlier frame, or a new one.
fn map(
    dets: &Detections,
    classes: &[PathClass],
    filter: &DetectionFilter,
    side_log2: i32,
) -> Option<Arc<Map>> {
    let mut key = Key {
        dets: std::ptr::from_ref(dets) as usize,
        generation: dets.generation(),
        len: dets.len(),
        filter: hash_of(&(&filter.hidden_sources, &filter.hidden_classes)),
        colours: 0,
        side_log2,
    };
    MAPS.with_borrow_mut(|kept| {
        let same = |m: &Map, k: &Key| {
            m.key.dets == k.dets && m.key.generation == k.generation && m.key.len == k.len
        };
        // The class colours, checked once a frame over the few classes.
        if let Some(m) = kept.iter().find(|m| same(m, &key)) {
            key.colours = colours_hash(dets, classes, &m.classes);
            // Other cells, or new colours: count again.
            kept.retain(|m| same(m, &key) && m.key.colours == key.colours);
        } else {
            kept.clear();
        }
        if let Some(i) = kept
            .iter()
            .position(|m| m.key.side_log2 == side_log2 && m.key.filter == key.filter)
        {
            let m = kept.remove(i);
            kept.push(m.clone());
            return Some(m);
        }
        let m = Arc::new(Map::build(dets, classes, filter, key)?);
        if kept.len() >= KEPT {
            kept.remove(0);
        }
        kept.push(m.clone());
        Some(m)
    })
}

/// Draw the cells as a map. When genes colour them, returns the average at
/// the bright end of each one's scale.
pub fn paint(
    painter: &egui::Painter,
    dets: &Detections,
    classes: &[PathClass],
    vp: &Viewport,
    screen: Rect,
    filter: &DetectionFilter,
    opacity: f32,
) -> Vec<f32> {
    let side_log2 = (f64::from(SQUARE) / vp.zoom).log2().ceil() as i32;
    let Some(m) = map(dets, classes, filter, side_log2) else {
        return Vec::new();
    };
    m.draw(painter, vp, screen, opacity);
    m.tops.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cell at each place, with its class and its transcripts of EPCAM.
    fn cells(at: &[([f32; 2], Option<&str>, f32)]) -> Detections {
        let mut d = Detections::new();
        let rows = at.iter().map(|&([x, y], class, v)| {
            let square = [[-2.0, -2.0], [2.0, -2.0], [2.0, 2.0], [-2.0, 2.0]];
            let cell = patina_api::Detection {
                nucleus: square.map(|[a, b]| [x + a, y + b]).to_vec(),
                class: class.map(str::to_owned),
                ..Default::default()
            };
            (cell, vec![v])
        });
        d.append(&["Gene: EPCAM".to_owned()], rows.collect());
        d
    }

    /// The map's colour at a place on the slide.
    fn at(m: &Map, p: [f32; 2]) -> Color32 {
        let [x, y] = [0, 1].map(|k| ((p[k] - m.origin[k]) / m.side) as usize);
        m.image.pixels[y * m.image.size[0] + x]
    }

    /// 40 x 40 places 50 pixels apart, 4 cells in each. The left half holds
    /// one transcript in every fourth cell, the right half none.
    fn tissue() -> Vec<([f32; 2], Option<&'static str>, f32)> {
        let place = |i: usize| [(i / 4 % 40) as f32 * 50.0, (i / 160) as f32 * 50.0];
        let value = |i: usize| f32::from(u8::from(i.is_multiple_of(4) && i / 4 % 40 < 20));
        (0..6400).map(|i| (place(i), None, value(i))).collect()
    }

    #[test]
    fn several_genes_keep_their_own_colours_from_afar() {
        let mut dets = cells(&tissue());
        // One gene in the left half, another in the right, and little of a
        // third everywhere.
        let row = |i: usize| {
            let left = i / 4 % 40 < 20;
            let one = |here: bool| if here { 9.0 } else { 0.0 };
            (
                i,
                vec![
                    one(left),
                    one(!left),
                    f32::from(u8::from(i.is_multiple_of(4))),
                ],
            )
        };
        let rows: Vec<(usize, Vec<f32>)> = (0..dets.len()).map(row).collect();
        let genes = ["Gene: EPCAM", "Gene: PTPRC", "Gene: CD3E"].map(str::to_owned);
        dets.set_values(&genes, &rows);
        let both = [genes[0].clone(), genes[1].clone()];
        dets.color_by_genes(&both, None).unwrap();
        let m = map(&dets, &[], &DetectionFilter::default(), 6).unwrap();
        assert_eq!(m.tops.len(), 2);
        let [left, right] = [500.0, 1500.0].map(|x| at(&m, [x, 1000.0]).to_srgba_unmultiplied());
        // EPCAM is pink, PTPRC yellow: more green than blue.
        assert!(left[0] > left[1] && left[2] > left[1], "{left:?}");
        assert!(right[0] > right[2] && right[1] > right[2], "{right:?}");
        // The third is thin, so its colour does not fill the section.
        dets.color_by_genes(&genes, None).unwrap();
        let m = map(&dets, &[], &DetectionFilter::default(), 6).unwrap();
        assert_eq!(m.tops[2], 2.5);
        assert_eq!(
            at(&m, [500.0, 1000.0]).to_srgba_unmultiplied()[..3],
            left[..3]
        );
    }

    #[test]
    fn it_is_smooth_and_fades_at_the_edge() {
        let dets = cells(&tissue());
        let m = map(&dets, &[], &DetectionFilter::default(), 6).unwrap();
        assert_eq!(m.side, 64.0);
        let row: Vec<i32> = (0..m.image.size[0])
            .map(|x| i32::from(at(&m, [m.origin[0] + x as f32 * 64.0 + 1.0, 1000.0]).a()))
            .collect();
        assert_eq!((row[0], *row.last().unwrap()), (0, 0), "{row:?}");
        let middle = row[row.len() / 2];
        assert!(middle > 100, "{row:?}");
        let step = row.windows(2).map(|w| (w[0] - w[1]).abs()).max().unwrap();
        assert!(step < middle * 2 / 3, "a hard edge: {row:?}");
    }

    #[test]
    fn a_place_has_the_colour_of_the_group_most_of_its_cells_are_in() {
        use patina_core::spatial::groups;
        // Mostly places of A on the left and of B on the right, with one in
        // four of the other among them.
        let class = |(i, (p, _, v)): (usize, ([f32; 2], Option<&'static str>, f32))| {
            let [across, down] = [i / 4 % 40, i / 160];
            let other = (across + 2 * down).is_multiple_of(4);
            (p, Some(if (across < 20) == other { "B" } else { "A" }), v)
        };
        let all: Vec<_> = tissue().into_iter().enumerate().map(class).collect();
        let mut dets = cells(&all);
        let two = groups::Settings {
            near: 4,
            groups: 2,
            ..Default::default()
        };
        let found = groups::group(&dets, &[], None, &two).unwrap();
        let color = |class: &str| {
            let most = |g: &&groups::Group| g.around.get(class).is_some_and(|p| *p > 50.0);
            found.0.groups.iter().find(most).unwrap().color
        };
        let want = [color("A"), color("B")];
        groups::keep(&mut dets, found);
        let m = map(&dets, &[], &DetectionFilter::default(), 6).unwrap();
        for (x, want) in [(500.0, want[0]), (1500.0, want[1])] {
            let got = at(&m, [x, 1000.0]).to_srgba_unmultiplied();
            let near = (0..3).all(|k| got[k].abs_diff(want[k]) < 4);
            assert!(near && got[3] > 150, "{got:?} for {want:?}");
        }
    }

    #[test]
    fn a_gene_in_few_cells_shows_where_it_is() {
        let mut all = tissue();
        // One cell far from the rest, with many transcripts.
        all.push(([3000.0, 1000.0], None, 9.0));
        let mut dets = cells(&all);
        dets.color_by(Some("Gene: EPCAM"), None, None).unwrap();
        let m = map(&dets, &[], &DetectionFilter::default(), 6).unwrap();
        // Its scale is that of the averages, and the one cell doesn't set it.
        let top = m.tops.first().copied().unwrap();
        assert_eq!(top, LEAST_TOP, "one in four is not a lot");
        let [with, without, lone] =
            [500.0, 1500.0, 3000.0].map(|x| at(&m, [x, 1000.0]).to_srgba_unmultiplied());
        assert!(
            (100..180).contains(&with[1]) && without[1] < 40,
            "{with:?} {without:?}"
        );
        assert!(lone[3] > 0 && lone[3] < with[3] / 3, "{lone:?} {with:?}");
    }

    /// Zooming, or turning a phone, changes the squares but not what a colour
    /// means.
    #[test]
    fn the_scale_stays_while_zooming() {
        let place = |i: usize| [(i % 200) as f32 * 10.0, (i / 200) as f32 * 10.0];
        // Rich at the left, less and less to the right, uneven throughout.
        let value = |i: usize| ((200 - i % 200) / 20 * (i * 7 % 3)) as f32;
        let all: Vec<_> = (0..40_000).map(|i| (place(i), None, value(i))).collect();
        let mut dets = cells(&all);
        dets.color_by(Some("Gene: EPCAM"), None, None).unwrap();
        let of = |log2: i32| map(&dets, &[], &DetectionFilter::default(), log2).unwrap();
        let far = of(7);
        for log2 in [6, 5, 3, 1] {
            assert_eq!(of(log2).tops, far.tops);
        }
        // Close by, an average still takes in enough cells.
        assert!(of(1).side >= 10.0, "{}", of(1).side);
    }

    #[test]
    fn it_is_counted_again_only_when_something_changed() {
        let all: Vec<_> = tissue()
            .into_iter()
            .enumerate()
            .map(|(i, (p, _, v))| (p, (i % 3 == 0).then_some("Tumor"), v))
            .collect();
        let dets = cells(&all);
        let red = [PathClass::new("Tumor", [200, 0, 0])];
        let green = [PathClass::new("Tumor", [0, 200, 0])];
        let filter = DetectionFilter::default();
        let first = map(&dets, &red, &filter, 6).unwrap();
        assert!(Arc::ptr_eq(&first, &map(&dets, &red, &filter, 6).unwrap()));
        let second = map(&dets, &green, &filter, 6).unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        let hide = |c: &str| DetectionFilter {
            hidden_classes: [c.to_owned()].into(),
            ..Default::default()
        };
        let third = map(&dets, &green, &hide("Tumor"), 6).unwrap();
        assert!(!Arc::ptr_eq(&second, &third));
    }

    /// Cells spread wide at a high zoom don't ask for more than a graphics
    /// card takes.
    #[test]
    fn it_stays_small() {
        let dets = cells(&[([0.0, 0.0], None, 0.0), ([90_000.0, 10.0], None, 0.0)]);
        let m = map(&dets, &[], &DetectionFilter::default(), 2).unwrap();
        assert!(m.image.size.iter().all(|&n| n <= MOST_SQUARES));
        assert!(at(&m, [90_000.0, 10.0]).a() > 0);
    }

    #[test]
    fn the_picture_matches_the_slide() {
        let dets = cells(&tissue());
        let ctx = egui::Context::default();
        let vp = Viewport {
            center: patina_core::Vec2::new(1000.0, 1000.0),
            zoom: 0.02,
        };
        let screen = Rect::from_min_max(
            patina_core::Vec2::new(0.0, 0.0),
            patina_core::Vec2::new(200.0, 200.0),
        );
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let painter = ui.ctx().layer_painter(egui::LayerId::background());
            paint(&painter, &dets, &[], &vp, screen, &Default::default(), 1.0);
        });
        assert_eq!(
            out.textures_delta
                .set
                .iter()
                .filter(|(id, _)| **id != egui::TextureId::default())
                .count(),
            1
        );
        out.textures_delta.clear();
    }
}
