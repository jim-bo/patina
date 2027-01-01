//! Groups of cells by who their neighbours are ("cellular neighbourhoods",
//! as in Schürch and others, *Cell* 2020): each cell is described by the
//! classes of the cells nearest to it, itself among them, and k-means puts
//! cells with alike surroundings in one group.
//!
//! The groups a slide gave can be found again on another ([`Model`]), and a
//! project's slides can be grouped together ([`fit`] on the surroundings of
//! all of them), so that a group means the same on each.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Annotation, Detections, Grid, Place, UNCLASSIFIED};
use crate::explore::Rng;
use crate::phi_triage::csv_cell;
use crate::slide_cells::{areas, found_by};

/// Each cell's group, 1 for the first.
pub const COLUMN: &str = "Neighbourhood group";
/// Different surroundings that k-means looks at; of more, it takes a draw.
const MOST: usize = 10_000;
/// Times k-means starts anew. The best of them is kept.
const STARTS: usize = 16;
/// Points tried for each next centre at a start.
const TRIES: usize = 4;
/// Classes below this share are left out of a group's short name.
const NAMED: f64 = 10.0;
/// From this percent of cells without a class on, a slide's groups need a
/// word of caution.
pub const MANY_UNKNOWN: f64 = 10.0;

/// The colour of each group.
pub const COLORS: [[u8; 3]; 12] = [
    [230, 85, 75],
    [70, 145, 225],
    [245, 190, 60],
    [85, 175, 95],
    [165, 110, 215],
    [60, 195, 200],
    [240, 135, 45],
    [235, 120, 180],
    [150, 105, 75],
    [165, 200, 70],
    [110, 120, 200],
    [200, 200, 205],
];

/// How to group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields, default)]
#[cfg_attr(feature = "openapi", schema(as = GroupSettings))]
pub struct Settings {
    /// How many cells make up a cell's surroundings: itself and the nearest.
    pub near: usize,
    /// How many groups to make.
    pub groups: usize,
    /// Only the cells inside the outlines of this annotation class.
    pub within: String,
    /// Find the groups of another result (its `model`) in place of learning
    /// new ones. `near` and `groups` are then its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub like: Option<Model>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            near: 10,
            groups: 6,
            within: String::new(),
            like: None,
        }
    }
}

impl Settings {
    /// Why these can't be used, if they can't.
    pub fn check(&self) -> Result<(), String> {
        if let Some(model) = &self.like {
            return model.check();
        }
        if !(3..=100).contains(&self.near) {
            return Err("a cell's surroundings (near) can be 3 to 100 cells".into());
        }
        if !(2..=COLORS.len()).contains(&self.groups) {
            let most = COLORS.len();
            return Err(format!("there can be 2 to {most} groups"));
        }
        Ok(())
    }

    /// With the numbers of the groups that are to be found again.
    pub(crate) fn settled(&self) -> Self {
        let mut s = self.clone();
        if let Some(m) = &self.like {
            (s.near, s.groups) = (m.near, m.centres.len());
        }
        s
    }
}

/// The surroundings of a slide's cells.
#[derive(Debug, Clone)]
pub struct Mixes {
    pub classes: Vec<String>,
    /// How many cells of each class are among a cell's nearest, and how many
    /// cells have just those. In order, so that the same cells always give
    /// the same groups.
    pub kinds: Vec<(Vec<u8>, usize)>,
    pub cells: usize,
    /// The cells looked at, and which of the kinds each one's are.
    rows: Vec<usize>,
    kind: Vec<u32>,
    /// How far the farthest of a cell's nearest lies, in pixels: the middle
    /// one and that of one cell in twenty.
    reach: [f64; 2],
}

impl Mixes {
    /// Without what is known of each cell: enough to learn groups from and
    /// to count them.
    pub fn counts_only(mut self) -> Self {
        (self.rows, self.kind) = (Vec::new(), Vec::new());
        self
    }

    /// The percent of the cells that have no class.
    pub fn classless(&self, d: &Detections) -> f64 {
        let n = self.sizes(d).get(UNCLASSIFIED).copied().unwrap_or(0);
        100.0 * n as f64 / self.cells.max(1) as f64
    }

    /// Cells of each class.
    fn sizes(&self, d: &Detections) -> BTreeMap<String, usize> {
        let mut out: BTreeMap<String, usize> = BTreeMap::new();
        for &i in &self.rows {
            let class = class_of(d, i);
            match out.get_mut(class) {
                Some(n) => *n += 1,
                None => _ = out.insert(class.to_owned(), 1),
            }
        }
        out
    }
}

fn class_of(d: &Detections, i: usize) -> &str {
    match d.items()[i].class.as_deref() {
        None | Some("") => UNCLASSIFIED,
        Some(c) => c,
    }
}

/// The `n` points nearest to each, itself first, handed to `f` with the
/// distance of the farthest.
fn nearest(at: &[[f64; 2]], n: usize, mut f: impl FnMut(usize, &[(f64, u32)])) {
    let grid = Grid::new(at, 0.0);
    // Bins a little wider than one cell each, or most of the work is
    // finding out that bins are empty.
    let grid = Grid::new(at, grid.wide * (n as f64 / 9.0).sqrt());
    let down = (grid.starts.len() - 1) / grid.across;
    let mut best: Vec<(f64, u32)> = Vec::with_capacity(n + 1);
    for &i in &grid.order {
        let p = at[i as usize];
        let [x, y] = [0, 1].map(|k| ((p[k] - grid.lo[k]) / grid.wide) as usize);
        best.clear();
        best.push((-1.0, i));
        for ring in 0..grid.across.max(down) {
            // Whatever lies in this ring is at least this far.
            let least = ring.saturating_sub(1) as f64 * grid.wide;
            if best.len() == n && best[n - 1].0 <= least * least {
                break;
            }
            let (y0, y1) = (y.saturating_sub(ring), (y + ring).min(down - 1));
            for row in y0..=y1 {
                let mut look = |a: usize, b: usize| {
                    let row = row * grid.across;
                    let (a, b) = (grid.starts[row + a], grid.starts[row + b]);
                    for &j in &grid.order[a as usize..b as usize] {
                        let q = at[j as usize];
                        let [dx, dy] = [p[0] - q[0], p[1] - q[1]];
                        let new = (dx * dx + dy * dy, j);
                        // Of cells equally far, the first counts.
                        if j == i || (best.len() == n && new >= best[n - 1]) {
                            continue;
                        }
                        let to = best.partition_point(|b| *b < new);
                        best.insert(to, new);
                        best.truncate(n);
                    }
                };
                let (left, right) = (x.checked_sub(ring), x + ring);
                if row + ring == y || row == y + ring {
                    look(left.unwrap_or(0), (right + 1).min(grid.across));
                    continue;
                }
                if let Some(x) = left {
                    look(x, x + 1);
                }
                if right < grid.across {
                    look(right, right + 1);
                }
            }
        }
        f(i as usize, &best);
    }
}

/// What is around each cell of a slide. The outlines are its annotations.
pub fn mixes(d: &Detections, drawn: &[Annotation], s: &Settings) -> Result<Mixes, String> {
    s.check()?;
    let s = &s.settled();
    if d.is_empty() {
        return Err("no cells have been detected on it".into());
    }
    let px = |i: usize| d.centroid(i).map(f64::from);
    let mut rows: Vec<usize> = (0..d.len()).collect();
    if !s.within.is_empty() {
        let of = |a: &&Annotation| a.class.as_deref() == Some(s.within.as_str());
        let area = areas(drawn.iter().filter(of));
        if area.0.is_empty() {
            return Err(format!("nothing on it is outlined as {}", s.within));
        }
        let place = Place::new(&area);
        rows.retain(|&i| place.contains(px(i)));
    }
    if rows.len() < s.near {
        return Err(format!(
            "it has {} cells to look at, fewer than the {} that make up one's surroundings",
            rows.len(),
            s.near
        ));
    }
    let mut classes: Vec<String> = Vec::new();
    let mut index: HashMap<&str, u32> = HashMap::new();
    for &i in &rows {
        index.entry(class_of(d, i)).or_default();
    }
    let mut names: Vec<&str> = index.keys().copied().collect();
    names.sort_unstable();
    for (k, n) in names.into_iter().enumerate() {
        index.insert(n, k as u32);
        classes.push(n.to_owned());
    }
    let class: Vec<u32> = rows.iter().map(|&i| index[class_of(d, i)]).collect();
    let at: Vec<[f64; 2]> = rows.iter().map(|&i| px(i)).collect();
    let mut seen: HashMap<Vec<u8>, u32> = HashMap::new();
    let mut kind = vec![0u32; rows.len()];
    let mut far = Vec::with_capacity(rows.len());
    let mut mix = vec![0u8; classes.len()];
    nearest(&at, s.near, |i, near| {
        mix.fill(0);
        for (_, j) in near {
            mix[class[*j as usize] as usize] += 1;
        }
        far.push(near[near.len() - 1].0.sqrt());
        kind[i] = match seen.get(&mix) {
            Some(k) => *k,
            None => {
                let k = seen.len() as u32;
                seen.insert(mix.clone(), k);
                k
            }
        };
    });
    let mut order: Vec<(Vec<u8>, u32)> = seen.into_iter().collect();
    order.sort_unstable();
    let mut place = vec![0u32; order.len()];
    for (new, (_, old)) in order.iter().enumerate() {
        place[*old as usize] = new as u32;
    }
    let mut kinds: Vec<(Vec<u8>, usize)> = order.into_iter().map(|(m, _)| (m, 0)).collect();
    for k in &mut kind {
        *k = place[*k as usize];
        kinds[*k as usize].1 += 1;
    }
    far.sort_unstable_by(f64::total_cmp);
    let reach = [0.5, 0.95].map(|q| super::quantile(&far, q));
    Ok(Mixes {
        classes,
        kinds,
        cells: rows.len(),
        rows,
        kind,
        reach,
    })
}

/// Groups as they were learned: what is around a cell of each, on average.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    /// How many cells make up a cell's surroundings, itself among them.
    pub near: usize,
    pub classes: Vec<String>,
    /// For each group, the share of each class among those cells, 0 to 1.
    pub centres: Vec<Vec<f64>>,
    /// Where they were learned, in words.
    #[serde(default)]
    pub learned_on: String,
}

/// The most common classes with their percent, in a few words.
fn most<'a>(mix: impl Iterator<Item = (&'a String, f64)>) -> String {
    let mut mix: Vec<(&String, f64)> = mix.collect();
    mix.sort_by(|a, b| b.1.total_cmp(&a.1));
    let some = mix
        .iter()
        .enumerate()
        .filter(|(i, (_, v))| *i == 0 || (*i < 3 && *v >= NAMED));
    let some: Vec<String> = some.map(|(_, (c, v))| format!("{c} {v:.0}%")).collect();
    some.join(", ")
}

impl Model {
    /// Why this is no set of groups, if it isn't.
    pub fn check(&self) -> Result<(), String> {
        let s = Settings {
            near: self.near,
            groups: self.centres.len(),
            ..Settings::default()
        };
        s.check()?;
        let whole = |c: &Vec<f64>| {
            let sum: f64 = c.iter().sum();
            c.len() == self.classes.len()
                && c.iter().all(|v| (0.0..=1.001).contains(v))
                && (sum - 1.0).abs() < 0.01
        };
        if self.centres.iter().all(whole) {
            Ok(())
        } else {
            Err("each group (centres) needs a share for each class, 1 together".into())
        }
    }

    /// What is most common around the cells of group `g`, in a few words:
    /// "Tumor 78%, Stroma 14%".
    pub fn name(&self, g: usize) -> String {
        let shares = self.centres[g].iter().map(|v| 100.0 * v);
        most(self.classes.iter().zip(shares))
    }

    /// Where these groups were learned and how, to tell them from others
    /// that were learned in the same place: "6 groups (10 nearest cells)
    /// learned on Slide 1".
    pub fn title(&self) -> String {
        let (n, near) = (self.centres.len(), self.near);
        format!(
            "{n} groups ({near} nearest cells) learned on {}",
            self.learned_on
        )
    }

    /// The group nearest to each kind of surroundings, and the classes that
    /// these groups don't know.
    pub fn assign(&self, m: &Mixes) -> (Vec<u8>, Vec<String>) {
        let to: Vec<Option<usize>> = m
            .classes
            .iter()
            .map(|c| self.classes.iter().position(|k| k == c))
            .collect();
        let mut x = vec![0.0; self.classes.len()];
        let group = |(mix, _): &(Vec<u8>, usize)| {
            x.fill(0.0);
            for (n, to) in mix.iter().zip(&to) {
                if let Some(to) = to {
                    x[*to] = f64::from(*n) / self.near as f64;
                }
            }
            closest(&x, &self.centres).0 as u8
        };
        let groups = m.kinds.iter().map(group).collect();
        let strange = m.classes.iter().zip(&to).filter(|(_, to)| to.is_none());
        (groups, strange.map(|(c, _)| c.clone()).collect())
    }
}

fn apart(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum()
}

/// The centre nearest to `x`, and the square of how far it is.
fn closest(x: &[f64], centres: &[Vec<f64>]) -> (usize, f64) {
    let mut best = (0, f64::INFINITY);
    for (k, c) in centres.iter().enumerate() {
        let far = apart(x, c);
        if far < best.1 {
            best = (k, far);
        }
    }
    best
}

/// k-means on points with weights: the best of several starts, each point
/// drawn by how far it lies from those before (k-means++). The same points
/// give the same groups every time.
fn kmeans(x: &[Vec<f64>], w: &[f64], k: usize) -> Vec<Vec<f64>> {
    let mut chance = Rng::new(717);
    let mut draw = |of: &[f64]| {
        let mut at = chance.unit() * of.iter().sum::<f64>();
        let hit = of.iter().position(|v| {
            at -= v;
            *v > 0.0 && at <= 0.0
        });
        hit.or_else(|| of.iter().rposition(|v| *v > 0.0))
    };
    let mut best = (f64::INFINITY, Vec::new());
    for _ in 0..STARTS {
        let mut centres: Vec<Vec<f64>> = Vec::with_capacity(k);
        let mut far = w.to_vec();
        while centres.len() < k {
            // Of a few draws, the one that leaves the least to the others.
            let mut kept: Option<(f64, usize, Vec<f64>)> = None;
            for _ in 0..if centres.is_empty() { 1 } else { TRIES } {
                let Some(p) = draw(&far) else { break };
                let first = centres.is_empty();
                let left = far.iter().zip(x).zip(w).map(|((f, y), w)| {
                    let new = w * apart(y, &x[p]);
                    if first { new } else { f.min(new) }
                });
                let left: Vec<f64> = left.collect();
                let sum = left.iter().sum();
                if kept.as_ref().is_none_or(|k| sum < k.0) {
                    kept = Some((sum, p, left));
                }
            }
            let Some((_, p, left)) = kept else { break };
            centres.push(x[p].clone());
            far = left;
        }
        let mut before = f64::INFINITY;
        for _ in 0..300 {
            let mut sums = vec![(0.0, vec![0.0; x[0].len()]); centres.len()];
            let mut cost = 0.0;
            for (x, w) in x.iter().zip(w) {
                let (g, far) = closest(x, &centres);
                cost += w * far;
                sums[g].0 += w;
                for (s, v) in sums[g].1.iter_mut().zip(x) {
                    *s += w * v;
                }
            }
            for (c, (n, sum)) in centres.iter_mut().zip(sums) {
                if n > 0.0 {
                    *c = sum.into_iter().map(|s| s / n).collect();
                }
            }
            if cost >= before * (1.0 - 1e-9) {
                break;
            }
            before = cost;
        }
        if before < best.0 {
            best = (before, centres);
        }
    }
    best.1
}

/// Learn groups from the surroundings on one slide or on several. Each slide
/// counts the same, however many cells it has. The first group is the one
/// with the most cells.
pub fn fit(slides: &[&Mixes], s: &Settings) -> Result<Model, String> {
    s.check()?;
    let mut classes: Vec<String> = slides.iter().flat_map(|m| m.classes.clone()).collect();
    classes.sort_unstable();
    classes.dedup();
    if classes.len() < 2 {
        return Err(format!(
            "all the cells are of one class ({}), so their surroundings are all the same",
            classes.concat()
        ));
    }
    let mut all: BTreeMap<Vec<u8>, f64> = BTreeMap::new();
    for m in slides {
        let to: Vec<usize> = m
            .classes
            .iter()
            .filter_map(|c| classes.binary_search(c).ok())
            .collect();
        for (mix, n) in &m.kinds {
            let mut wide = vec![0u8; classes.len()];
            for (n, to) in mix.iter().zip(&to) {
                wide[*to] = *n;
            }
            *all.entry(wide).or_default() += *n as f64 / m.cells as f64;
        }
    }
    if all.len() < s.groups {
        return Err(format!(
            "the cells have only {} different surroundings: ask for fewer groups",
            all.len()
        ));
    }
    let shares =
        |mix: &Vec<u8>| -> Vec<f64> { mix.iter().map(|n| f64::from(*n) / s.near as f64).collect() };
    let x: Vec<Vec<f64>> = all.keys().map(shares).collect();
    let w: Vec<f64> = all.into_values().collect();
    let centres = if x.len() <= MOST {
        kmeans(&x, &w, s.groups)
    } else {
        // A draw of the cells, each as likely as the next, at even steps so
        // that common surroundings are drawn as often as they should be.
        let step = w.iter().sum::<f64>() / MOST as f64;
        let (mut some, mut weights) = (Vec::new(), Vec::new());
        let (mut sum, mut next) = (0.0, step * Rng::new(717).unit());
        for (x, w) in x.iter().zip(&w) {
            sum += w;
            let mut hits = 0.0;
            while next < sum {
                hits += 1.0;
                next += step;
            }
            if hits > 0.0 {
                some.push(x.clone());
                weights.push(hits);
            }
        }
        kmeans(&some, &weights, s.groups)
    };
    let mut sizes = vec![0.0; centres.len()];
    for (x, w) in x.iter().zip(&w) {
        sizes[closest(x, &centres).0] += w;
    }
    let mut order: Vec<usize> = (0..centres.len()).collect();
    order.sort_by(|a, b| sizes[*b].total_cmp(&sizes[*a]));
    Ok(Model {
        near: s.near,
        classes,
        centres: order.into_iter().map(|g| centres[g].clone()).collect(),
        learned_on: String::new(),
    })
}

/// One group on a slide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Group {
    /// What is most common around its cells, from where the groups were
    /// learned.
    pub name: String,
    pub color: [u8; 3],
    pub cells: usize,
    /// Of the cells looked at.
    pub percent: f64,
    /// What is around its cells here: the percent of each class.
    pub around: BTreeMap<String, f64>,
}

/// The groups of a slide's cells, and how they were made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Groups {
    pub settings: Settings,
    pub cells: usize,
    /// The cells of each class.
    pub classes: BTreeMap<String, usize>,
    pub groups: Vec<Group>,
    /// To find the same groups on another slide.
    pub model: Model,
    /// Where the groups come from, when they were not learned on this slide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub learned_on: Option<String>,
    /// How far a cell's surroundings reach, in µm: half of them no farther
    /// than the first, 19 in 20 no farther than the second.
    pub reach_um: Option<[f64; 2]>,
    pub notes: Vec<String>,
    pub found_by: String,
    pub checked: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub classes_from: Vec<String>,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    pub of: String,
}

/// The cells in each group and, for each, the cells of each class around.
fn tally(m: &Mixes, group: &[u8], k: usize) -> Vec<(usize, Vec<usize>)> {
    let mut out = vec![(0, vec![0; m.classes.len()]); k];
    for ((mix, n), g) in m.kinds.iter().zip(group) {
        let (cells, around) = &mut out[usize::from(*g)];
        *cells += n;
        for (a, c) in around.iter_mut().zip(mix) {
            *a += n * usize::from(*c);
        }
    }
    out
}

/// The percent of a slide's cells in each group.
pub fn shares(m: &Mixes, model: &Model) -> Vec<f64> {
    let group = model.assign(m).0;
    let all = tally(m, &group, model.centres.len());
    let percent = |(n, _): &(usize, Vec<usize>)| 100.0 * *n as f64 / m.cells as f64;
    all.iter().map(percent).collect()
}

/// Group a slide's cells: into groups learned on them, or into those that
/// the settings name.
pub fn group(
    d: &Detections,
    drawn: &[Annotation],
    microns_per_pixel: Option<f64>,
    s: &Settings,
) -> Result<(Groups, Vec<f32>), String> {
    s.check()?;
    let mut s = s.settled();
    let m = mixes(d, drawn, &s)?;
    let (model, learned_on) = match s.like.take() {
        Some(model) => {
            let from = match model.learned_on.as_str() {
                "" => "another slide".to_owned(),
                from => from.to_owned(),
            };
            (model, Some(from))
        }
        None => (fit(&[&m], &s)?, None),
    };
    let (group, strange) = model.assign(&m);
    let mut notes = Vec::new();
    if !strange.is_empty() {
        notes.push(format!(
            "The groups were learned without the class{} {}, so cells of {} count as nothing around a cell.",
            if strange.len() == 1 { "" } else { "es" },
            strange.join(", "),
            if strange.len() == 1 { "it" } else { "them" },
        ));
    }
    let unknown = m.classless(d);
    if unknown >= MANY_UNKNOWN {
        notes.push(format!(
            "{unknown:.0}% of these cells have no class. Surroundings with many of them say little, and the other groups come out smaller than they are."
        ));
    }
    let mut each = vec![f32::NAN; d.len()];
    for (i, k) in m.rows.iter().zip(&m.kind) {
        each[*i] = f32::from(group[*k as usize]) + 1.0;
    }
    let groups = tally(&m, &group, model.centres.len());
    let groups = groups.into_iter().enumerate().map(|(g, (n, around))| {
        let all = (n * s.near).max(1) as f64;
        let around = m.classes.iter().zip(around).filter(|(_, a)| *a > 0);
        Group {
            name: model.name(g),
            color: COLORS[g % COLORS.len()],
            cells: n,
            percent: 100.0 * n as f64 / m.cells as f64,
            around: around
                .map(|(c, a)| (c.clone(), 100.0 * a as f64 / all))
                .collect(),
        }
    });
    let (found_by, checked) = found_by(&d.runs);
    let result = Groups {
        cells: m.cells,
        classes: m.sizes(d),
        groups: groups.collect(),
        model,
        learned_on,
        reach_um: microns_per_pixel
            .filter(|v| *v > 0.0)
            .map(|v| m.reach.map(|r| r * v)),
        notes,
        found_by,
        checked: checked.into(),
        classes_from: super::classes_from(d),
        version: env!("CARGO_PKG_VERSION").into(),
        author: None,
        created: None,
        of: super::fingerprint(d, drawn, |c| c == s.within),
        settings: s,
    };
    Ok((result, each))
}

impl Group {
    /// What is most common around its cells on this slide; what it is where
    /// the groups were learned if the slide has none.
    pub fn here(&self) -> String {
        match self.around.is_empty() {
            true => self.name.clone(),
            false => most(self.around.iter().map(|(c, v)| (c, *v))),
        }
    }
}

impl Groups {
    /// Whether the cells, their classes and the outlines are still those
    /// that were grouped.
    pub fn is_current(&self, d: &Detections, drawn: &[Annotation]) -> bool {
        self.of == super::fingerprint(d, drawn, |c| c == self.settings.within)
    }

    /// How they were made, a name and a value each.
    pub fn method(&self) -> Vec<(String, String)> {
        let near = self.settings.near;
        let mut out: Vec<(String, String)> = Vec::new();
        let mut say = |k: &str, v: String| out.push((k.into(), v));
        say("Program", format!("Patina {}", self.version));
        say("Cells found by", self.found_by.clone());
        say("Cells checked by a person", self.checked.clone());
        say("Cells grouped", self.cells.to_string());
        say(
            "Surroundings of a cell",
            format!("the {near} cells with the nearest centroids, itself among them"),
        );
        if let Some([half, most]) = self.reach_um {
            say(
                "Surroundings reach",
                format!("{half:.1} µm for half of the cells, {most:.1} µm for 95%"),
            );
        }
        say(
            "Groups",
            match &self.learned_on {
                Some(from) => format!(
                    "{}, as learned on {from} by k-means on the share of each class; a cell is in the group whose shares are closest",
                    self.groups.len()
                ),
                None => format!(
                    "{}, by k-means on the share of each class, the best of {STARTS} starts",
                    self.groups.len()
                ),
            },
        );
        if !self.settings.within.is_empty() {
            say("Only cells in outlines of", self.settings.within.clone());
        }
        for rule in &self.classes_from {
            say("Classes from", rule.clone());
        }
        if let Some(a) = &self.author {
            say("Grouped by", a.clone());
        }
        if let Some(t) = &self.created {
            say("Grouped on", t.clone());
        }
        for n in &self.notes {
            say("Note", n.clone());
        }
        out
    }

    /// The method and every number as one table (CSV).
    pub fn csv(&self, current: bool) -> String {
        let mut out = String::from("Kind,Name,Class,Value,Unit\n");
        let mut row = |a: &str, b: &str, c: &str, v: &str, unit: &str| {
            let v = v.parse::<f64>().map_or_else(|_| csv_cell(v), |_| v.into());
            let line = [a, b, c].map(csv_cell).join(",");
            out.push_str(&format!("{line},{v},{unit}\n"));
        };
        for (k, v) in self.method() {
            row("Method", &k, "", &v, "");
        }
        if !current {
            let why = "the cells, their classes or the outlines have changed since";
            row("Method", "Out of date", "", why, "");
        }
        for (c, n) in &self.classes {
            row("All cells", "", c, &n.to_string(), "cells");
        }
        for (g, of) in self.groups.iter().enumerate() {
            let name = format!("Group {}", g + 1);
            row(&name, "Mostly", "", &of.name, "");
            row(&name, "Cells", "", &of.cells.to_string(), "cells");
            row(&name, "Share of cells", "", &of.percent.to_string(), "%");
            for c in self.classes.keys() {
                let v = of.around.get(c).copied().unwrap_or(0.0);
                row(&name, "Around its cells", c, &v.to_string(), "%");
            }
        }
        out
    }
}

/// Keep the groups with the cells, in the place of those before, and colour
/// the cells by them.
pub fn keep(d: &mut Detections, (r, each): (Groups, Vec<f32>)) {
    remove(d);
    let rows: Vec<(usize, Vec<f32>)> = each.into_iter().map(|v| vec![v]).enumerate().collect();
    d.set_values(&[COLUMN.to_owned()], &rows);
    d.explore.groups = Some(r);
    // There is such a column now, so this can't fail.
    _ = d.color_by(Some(COLUMN), None, None);
    d.touch();
}

/// Take the groups away. False where there are none.
pub fn remove(d: &mut Detections) -> bool {
    if d.explore.groups.take().is_none() {
        return false;
    }
    if d.colored_by().is_some_and(|b| b.0.column == COLUMN) {
        d.explore.color_by = None;
    }
    d.drop_columns(&[COLUMN.to_owned()]);
    d.touch();
    true
}

pub fn schema() -> Value {
    json!({
        "near": {"type": "integer", "minimum": 3, "maximum": 100, "description": "How many cells make up a cell's surroundings: itself and the nearest ones (default 10)"},
        "groups": {"type": "integer", "minimum": 2, "maximum": COLORS.len(), "description": "How many groups to make (default 6). There is no right number: try a few, and keep the one whose groups you can name"},
        "like": {"type": "object", "description": "The model of another result, as it is there: find those groups again, so that a group means the same on both slides. near and groups then come from it"},
        "within": {"type": "string", "description": "Only the cells inside outlines of this annotation class. Cells outside are not looked at, not even as neighbours"}
    })
}

/// A result as people and agents read it.
pub fn describe(r: &Groups, current: bool) -> Value {
    let mut v = json!(r);
    v["current"] = json!(current);
    v["column"] = json!(COLUMN);
    if let Some(o) = v.as_object_mut() {
        o.remove("of");
    }
    v
}
