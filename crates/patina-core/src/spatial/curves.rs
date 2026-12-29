//! The same questions at every distance up to one, as curves: G-cross (who
//! has one within r), Ripley's cross-K (how many there are within r) and
//! co-occurrence (what lies within r of a class).
//!
//! Tissue is not an even field of cells, so the curve of an even field (πr²
//! for K) says mostly that tissue has parts. The one to compare with is the
//! same cells with their classes dealt out anew, and like the join counts in
//! [`super`] it has a closed form here: nothing is drawn at random.

use serde::{Deserialize, Serialize};

use super::{Grid, Place, by_chance};

/// How many distances a curve has.
pub const STEPS: usize = 20;

/// What the curves have at each distance in `at_um`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Curves {
    /// Distances in µm.
    pub at_um: Vec<f64>,
    /// G-cross: the percent of `from` cells with a `to` cell this near.
    pub g: Vec<f64>,
    /// The same if the classes were dealt out anew.
    pub g_chance: Vec<f64>,
    /// G-cross corrected for the edge of the tissue (Kaplan-Meier). None
    /// where it is not known where the tissue ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g_corrected: Option<Vec<f64>>,
    /// Pairs this near, divided by those that chance gives: K-cross over the
    /// K of the same cells with their classes dealt out anew.
    pub times_chance: Vec<Option<f64>>,
    /// The standard deviation of that number under chance.
    pub chance_sd: Vec<Option<f64>>,
    /// The same two for the pairs at each distance and not nearer: those
    /// farther apart than the step before. A sum up to a distance still
    /// holds all that lies nearer, so it meets chance too late.
    #[serde(default)]
    pub ring_times_chance: Vec<Option<f64>>,
    #[serde(default)]
    pub ring_sd: Vec<Option<f64>>,
    /// Ripley's K. None where it is not known where the tissue ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ripley: Option<Ripley>,
    /// Co-occurrence of each class with `from`: its share of the cells this
    /// near to a `from` cell, over its share of those this near to any cell.
    pub around: Vec<Around>,
}

/// Ripley's cross-K with the border correction: only cells farther than r
/// from the edge are asked who lies within r of them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ripley {
    /// In µm². An even field of cells has πr².
    pub k: Vec<Option<f64>>,
    /// K of all cells, whatever their class: what chance gives.
    pub k_chance: Vec<Option<f64>>,
    /// How many `from` cells were far enough from the edge.
    pub asked: Vec<usize>,
    pub area_mm2: f64,
    /// Whose outlines hold that area, in words.
    #[serde(default)]
    pub of: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Around {
    pub class: String,
    pub values: Vec<Option<f64>>,
}

impl Ripley {
    /// Besag's L, √(K/π), in µm. An even field of cells has r.
    pub fn l(k: &[Option<f64>]) -> Vec<Option<f64>> {
        let l = |k: f64| (k / std::f64::consts::PI).sqrt();
        k.iter().map(|k| k.map(l)).collect()
    }
}

impl Curves {
    /// The mean height of G-cross and of its chance, from 0 to the last
    /// distance, in percent: the area under the curve over its width.
    pub fn mean_g(&self) -> [f64; 2] {
        // Trapezoids of even width, and nothing at a distance of 0.
        [&self.g, &self.g_chance].map(|g| {
            let last = g.last().copied().unwrap_or(0.0);
            (g.iter().sum::<f64>() - last / 2.0) / g.len().max(1) as f64
        })
    }
}

/// The cells and what to ask of them. Distances and places are in µm.
pub(super) struct Asked<'a> {
    pub at: &'a [[f64; 2]],
    pub class: &'a [usize],
    pub names: &'a [String],
    pub sizes: &'a [usize],
    pub from: usize,
    pub to: usize,
    /// How far each cell is from the nearest of `to`.
    pub nearest: &'a [f32],
    pub up_to: f64,
    /// Where the tissue was searched for cells, and its area in µm².
    pub window: Option<(&'a Place, f64)>,
    pub window_of: String,
}

pub(super) fn curves(q: &Asked) -> Curves {
    let (n, k) = (q.at.len(), q.names.len());
    let step = q.up_to / STEPS as f64;
    let ends: Vec<f64> = (1..=STEPS).map(|i| step * i as f64).collect();
    // How far each cell is from the edge, and NaN outside it.
    let edge: Option<Vec<f64>> = q.window.map(|(w, _)| {
        let far = |p: &[f64; 2]| {
            if w.contains(*p) {
                w.to_edge(*p)
            } else {
                f64::NAN
            }
        };
        q.at.iter().map(far).collect()
    });

    // Ordered pairs at each step: of `from` with each class, and of each
    // class with any cell.
    let mut around_from = vec![[0u64; STEPS]; k];
    let mut around_any = vec![[0u64; STEPS]; k];
    // Σ d(d − 1) of the cells' numbers of neighbours, and how many cells
    // have how many.
    let mut sharing = [0.0f64; STEPS];
    let mut ring_sharing = [0.0f64; STEPS];
    let mut having: Vec<Vec<u32>> = vec![Vec::new(); STEPS];
    // For K: cells far enough from the edge, and those near them.
    let mut asked = [[0u64; STEPS]; 2];
    let mut near = [[0u64; STEPS]; 2];

    let grid = Grid::new(q.at, q.up_to);
    for &i in &grid.order {
        let i = i as usize;
        let mine = q.class[i];
        let (mut all, mut to) = ([0u32; STEPS], [0u32; STEPS]);
        grid.around(q.at, i, q.up_to, |j, far| {
            let s = ((far / step).ceil() as usize).clamp(1, STEPS) - 1;
            all[s] += 1;
            to[s] += u32::from(q.class[j] == q.to);
            if mine == q.from {
                around_from[q.class[j]][s] += 1;
            }
        });
        let edge = edge.as_ref().map_or(f64::NAN, |e| e[i]);
        let (mut a, mut t) = (0u32, 0u32);
        for s in 0..STEPS {
            around_any[mine][s] += u64::from(all[s]);
            let ring = f64::from(all[s]);
            ring_sharing[s] += ring * (ring - 1.0);
            a += all[s];
            t += to[s];
            sharing[s] += f64::from(a) * (f64::from(a) - 1.0);
            let h = &mut having[s];
            if h.len() <= a as usize {
                h.resize(a as usize + 1, 0);
            }
            h[a as usize] += 1;
            if edge >= ends[s] {
                asked[1][s] += 1;
                near[1][s] += u64::from(a);
                if mine == q.from {
                    asked[0][s] += 1;
                    near[0][s] += u64::from(t);
                }
            }
        }
    }
    // Before they are added up: the pairs of each step alone.
    let same = q.from == q.to;
    let against = |from: &[[u64; STEPS]], any: &[[u64; STEPS]], sharing: &[f64; STEPS]| {
        let one = |s: usize| {
            let edges = any.iter().map(|a| a[s]).sum::<u64>() as f64 / 2.0;
            let sizes = (q.sizes[q.from], q.sizes[q.to]);
            let (e, v) = by_chance(n, sizes, same, edges, sharing[s]);
            let found = from[q.to][s] as f64 / if same { 2.0 } else { 1.0 };
            (e > 0.0).then(|| (found / e, v.max(0.0).sqrt() / e))
        };
        let both: Vec<Option<(f64, f64)>> = (0..STEPS).map(one).collect();
        let part = |f: fn((f64, f64)) -> f64| both.iter().map(|b| b.map(f)).collect();
        let (times, sd): (Vec<Option<f64>>, Vec<Option<f64>>) = (part(|b| b.0), part(|b| b.1));
        (times, sd)
    };
    let (ring_times_chance, ring_sd) = against(&around_from, &around_any, &ring_sharing);
    for of in around_from.iter_mut().chain(&mut around_any) {
        for s in 1..STEPS {
            of[s] += of[s - 1];
        }
    }

    // ---- G-cross ----
    let far: Vec<f64> = (0..n)
        .filter(|&i| q.class[i] == q.from)
        .map(|i| f64::from(q.nearest[i]))
        .collect();
    let g = ends.iter().map(|r| {
        let close = far.iter().filter(|x| **x <= *r).count();
        100.0 * close as f64 / far.len() as f64
    });
    // A cell with d neighbours has none of `to` among them if the other
    // cells' classes fall so: a hypergeometric chance.
    let others = (n - 1) as f64;
    let given = (q.sizes[q.to] - usize::from(q.from == q.to)) as f64;
    let g_chance = having.iter().map(|h| {
        let (mut none, mut missed) = (1.0, 0.0);
        for (d, cells) in h.iter().enumerate() {
            missed += none * f64::from(*cells);
            let left = others - d as f64;
            none *= if left > 0.0 {
                ((left - given) / left).max(0.0)
            } else {
                0.0
            };
        }
        100.0 * (1.0 - missed / n as f64)
    });
    let g_corrected = edge.as_ref().map(|edge| {
        let of_from = (0..n).filter(|&i| q.class[i] == q.from && edge[i].is_finite());
        kaplan_meier(of_from.map(|i| (f64::from(q.nearest[i]), edge[i])), &ends)
    });

    let (times_chance, chance_sd) = against(&around_from, &around_any, &sharing);

    // ---- K ----
    let ripley = q.window.zip(edge.as_ref()).map(|((_, area), edge)| {
        let inside = |c: Option<usize>| {
            let there = (0..n).filter(|&i| edge[i].is_finite());
            there.filter(|&i| c.is_none_or(|c| q.class[i] == c)).count() as f64
        };
        let k = |of: usize, cells: f64| -> Vec<Option<f64>> {
            let one = |s: usize| {
                let from = asked[of][s] as f64;
                (from > 0.0 && cells > 0.0).then(|| area * near[of][s] as f64 / (from * cells))
            };
            (0..STEPS).map(one).collect()
        };
        Ripley {
            k: k(0, inside(Some(q.to))),
            k_chance: k(1, inside(None)),
            asked: asked[0].iter().map(|n| *n as usize).collect(),
            area_mm2: area / 1e6,
            of: q.window_of.clone(),
        }
    });

    // ---- co-occurrence ----
    let sum = |of: &[[u64; STEPS]], s: usize| of.iter().map(|a| a[s]).sum::<u64>() as f64;
    let around = q.names.iter().enumerate().map(|(c, name)| {
        let one = |s: usize| {
            let here = around_from[c][s] as f64 / sum(&around_from, s);
            let anywhere = around_any[c][s] as f64 / sum(&around_any, s);
            Some(here / anywhere).filter(|x| x.is_finite())
        };
        Around {
            class: name.clone(),
            values: (0..STEPS).map(one).collect(),
        }
    });

    Curves {
        g: g.collect(),
        g_chance: g_chance.collect(),
        g_corrected,
        times_chance,
        chance_sd,
        ring_times_chance,
        ring_sd,
        ripley,
        around: around.collect(),
        at_um: ends,
    }
}

/// The percent of cells with one within each of `ends`, where a cell whose
/// nearest lies beyond the edge is known only to have none as near as the
/// edge. `cells` has both distances of each.
fn kaplan_meier(cells: impl Iterator<Item = (f64, f64)>, ends: &[f64]) -> Vec<f64> {
    let mut seen: Vec<(f64, bool)> = cells
        .map(|(nearest, edge)| (nearest.min(edge), nearest <= edge))
        .collect();
    // At the same distance, those found come before those lost.
    seen.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
    let (mut without, mut i) = (1.0, 0);
    let mut out = Vec::with_capacity(ends.len());
    for r in ends {
        while i < seen.len() && seen[i].0 <= *r {
            if seen[i].1 {
                without *= 1.0 - 1.0 / (seen.len() - i) as f64;
            }
            i += 1;
        }
        out.push(100.0 * (1.0 - without));
    }
    out
}

/// A plot of one of the curves, the same in every app.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct View {
    pub name: &'static str,
    /// `%`, `µm` or `×`.
    pub unit: &'static str,
    pub lines: Vec<Line>,
    /// Where 95 of 100 results would lie by chance, low and high.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub range: Vec<[Option<f64>; 2]>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    pub name: String,
    pub values: Vec<Option<f64>>,
    /// Something to compare with, not a result.
    pub reference: bool,
    /// Which colour: a class has the same one on every slide with the same
    /// classes.
    pub hue: usize,
}

/// Most classes in the plot of co-occurrence, which is how many colours
/// there are.
const MOST: usize = 8;
/// K is not drawn from fewer cells than this.
const FEWEST: usize = 30;

impl Curves {
    /// The plots of these curves. `common` has the classes, the commonest
    /// first.
    pub fn views(&self, from: &str, to: &str, common: &[&str]) -> Vec<View> {
        let line = |name: &str, values: Vec<Option<f64>>, reference: bool| Line {
            name: name.to_owned(),
            values,
            reference,
            hue: 0,
        };
        let some = |v: &[f64]| v.iter().copied().map(Some).collect::<Vec<_>>();
        let pair = format!("{from} to {to}");
        let ones = || line("Chance", vec![Some(1.0); self.at_um.len()], true);
        let mut out = vec![View {
            name: "G-cross",
            unit: "%",
            lines: vec![
                line(&pair, some(&self.g), false),
                line("Chance", some(&self.g_chance), true),
            ],
            range: Vec::new(),
            text: format!(
                "The share of the cells classed as {from} that have at least one classed as \
                 {to} this near. Above chance, they lie nearer to each other than if the \
                 classes were dealt out at random."
            ),
        }];
        if let Some(k) = &self.ripley {
            let enough = k.asked.iter().take_while(|n| **n >= FEWEST).count();
            let less_r = |k: &[Option<f64>]| {
                let l = Ripley::l(k).into_iter().zip(&self.at_um).enumerate();
                l.map(|(i, (l, r))| l.filter(|_| i < enough).map(|l| l - r))
                    .collect::<Vec<_>>()
            };
            let zero = vec![Some(0.0); self.at_um.len()];
            let mut text = format!(
                "L(r) − r: Ripley's K as a distance, √(K/π), less the distance itself, \
                 corrected for the edge of the tissue. Higher means more {to} around {from}. \
                 Compare with chance: tissue is hardly ever an even field of cells."
            );
            if let Some(r) = self.at_um.get(enough) {
                text.push_str(&format!(
                    " Not drawn from {r} µm on: fewer than {FEWEST} of the {from} lie that far \
                     from the edge."
                ));
            }
            out.push(View {
                name: "Ripley's L",
                unit: "µm",
                lines: vec![
                    line(&pair, less_r(&k.k), false),
                    line("Chance (all cells)", less_r(&k.k_chance), true),
                    line("Evenly spread cells", zero, true),
                ],
                range: Vec::new(),
                text,
            });
        }
        let range = |sd: &Option<f64>| {
            let by = sd.map(|sd| 1.96 * sd);
            [by.map(|b| (1.0 - b).max(0.0)), by.map(|b| 1.0 + b)]
        };
        let mut upto = line("Up to this far apart", self.times_chance.clone(), false);
        upto.hue = 1;
        out.push(View {
            name: "Pairs against chance",
            unit: "×",
            lines: vec![
                line("This far apart", self.ring_times_chance.clone(), false),
                upto,
                ones(),
            ],
            range: self.ring_sd.iter().map(range).collect(),
            text: format!(
                "Pairs of {from} and {to}, over the number that chance gives. {} The grey area \
                 holds 95 of 100 results by chance for pairs this far apart; with many cells it \
                 is too thin to see, and lying outside it says little.",
                self.meets_chance()
            ),
        });
        let mut shown: Vec<&str> = common.iter().copied().take(MOST).collect();
        if !shown.contains(&to) {
            shown.pop();
            shown.push(to);
        }
        let of = |c: &&str| self.around.iter().position(|a| a.class == *c);
        let few = self.around.len() <= MOST;
        let mut lines: Vec<Line> = shown
            .iter()
            .filter_map(of)
            .enumerate()
            .map(|(i, at)| Line {
                hue: if few { at } else { i },
                ..line(
                    &self.around[at].class,
                    self.around[at].values.clone(),
                    false,
                )
            })
            .collect();
        lines.push(ones());
        let more = if common.len() > shown.len() {
            format!(" Shown: {} of {} classes.", shown.len(), common.len())
        } else {
            String::new()
        };
        out.push(View {
            name: "Co-occurrence",
            unit: "×",
            lines,
            range: Vec::new(),
            text: format!(
                "What lies up to this far from the {from}: the share of each class there, \
                 over its share around any cell. 1× is no more than anywhere. It holds all that \
                 lies nearer too, so it can't tell where something stops.{more}"
            ),
        });
        out
    }

    /// Where the pairs at each distance first reach chance, in words.
    fn meets_chance(&self) -> String {
        let known = self.at_um.iter().zip(&self.ring_times_chance);
        let known: Vec<(f64, f64)> = known.filter_map(|(r, t)| Some((*r, (*t)?))).collect();
        let (Some(first), Some(last)) = (known.first(), self.at_um.last()) else {
            return "There are no pairs this near.".into();
        };
        let side = if first.1 < 1.0 { "fewer" } else { "more" };
        let crossed = known.windows(2).find(|w| (w[1].1 < 1.0) != (first.1 < 1.0));
        match crossed {
            Some(&[(r0, a), (r1, b)]) => {
                // Pairs of a step lie halfway through it, on average.
                let half = (r1 - r0) / 2.0;
                let at = r0 + (r1 - r0) * (1.0 - a) / (b - a) - half;
                format!(
                    "Close by there are {side} than that; pairs this far apart first reach it \
                     at about {at:.0} µm."
                )
            }
            _ => format!("There are {side} than that at every distance up to {last} µm."),
        }
    }
}
