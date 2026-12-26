//! From measured tumours to two groups of patients, and what sets the groups
//! apart.

use std::collections::BTreeMap;

use patina_stats::compare::{false_discovery, fisher_exact, spearman, t_test};
use patina_stats::survival::{Followed, Hazard, hazard_ratio, log_rank};

use crate::groups::{agreement, k_means, silhouette};
use crate::network::{Part, Square, linked, partial_correlations, parts};
use crate::transport::{Links, distance};

/// How to get from features to groups.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Grouping {
    /// Features this correlated with tumour volume, or more, are left out.
    pub volume_correlation: f64,
    /// How sparse the network is: see [`partial_correlations`].
    pub gamma: f64,
    /// Links weaker than this partial correlation are cut.
    pub weakest: f64,
    /// Which part of the network groups the patients, 1 for the largest.
    pub part: usize,
    pub scale: Scale,
    /// Group by exactly these features, whatever part the network puts them
    /// in: to repeat a study that names its features.
    pub features: Vec<String>,
}

impl Default for Grouping {
    fn default() -> Self {
        Self {
            volume_correlation: 0.8,
            gamma: 0.5,
            weakest: 0.15,
            part: 1,
            scale: Scale::All,
            features: Vec::new(),
        }
    }
}

/// Which features are brought to the range 0 to 1 before patients are
/// compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scale {
    /// Every feature, so that each counts alike.
    All,
    /// Only those with a negative value, which the distance can't take. The
    /// others keep their units, so those with large numbers decide.
    OnlyNegative,
}

/// The features of a cohort: `values[f][p]` is feature `f` of patient `p`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table {
    pub names: Vec<String>,
    pub values: Vec<Vec<f64>>,
}

impl Table {
    pub fn column(&self, name: &str) -> Option<&[f64]> {
        let i = self.names.iter().position(|n| n == name)?;
        Some(&self.values[i])
    }

    /// The same features of only the patients at `keep`.
    pub fn of(&self, keep: &[usize]) -> Table {
        let pick = |v: &Vec<f64>| keep.iter().map(|p| v[*p]).collect();
        Table {
            names: self.names.clone(),
            values: self.values.iter().map(pick).collect(),
        }
    }
}

/// The feature that every other is checked against.
pub const VOLUME: &str = "shape_volume";

/// The network of features and its parts.
#[derive(Debug, Clone)]
pub struct Network {
    /// The features in it. Volume itself is one.
    pub table: Table,
    /// Left out for following volume.
    pub followed_volume: usize,
    /// Left out for having no value in some patient, or the same in all.
    pub unusable: usize,
    links: Square,
    weakest: f64,
    pub parts: Vec<Part>,
}

impl Network {
    pub fn new(all: &Table, how: &Grouping) -> Result<Network, String> {
        let volume = all.column(VOLUME).ok_or("tumour volume was not measured")?;
        let mut table = Table::default();
        let (mut followed_volume, mut unusable) = (0, 0);
        for (name, v) in all.names.iter().zip(&all.values) {
            if v.iter().any(|x| !x.is_finite()) || v.iter().all(|x| *x == v[0]) {
                unusable += 1;
                continue;
            }
            let follows = spearman(v, volume).is_some_and(|t| {
                t.statistic.abs() >= how.volume_correlation && name.as_str() != VOLUME
            });
            if follows {
                followed_volume += 1;
                continue;
            }
            table.names.push(name.clone());
            table.values.push(v.clone());
        }
        let links = partial_correlations(&table.values, how.gamma);
        Ok(Network {
            parts: parts(&links, how.weakest),
            weakest: how.weakest,
            table,
            followed_volume,
            unusable,
            links,
        })
    }

    /// A network of only the features `how` names, all in one part.
    pub fn named(all: &Table, how: &Grouping) -> Result<Network, String> {
        let mut table = Table::default();
        for name in &how.features {
            let v = all.column(name);
            let v = v.ok_or_else(|| format!("no feature is called {name}"))?;
            if v.iter().any(|x| !x.is_finite()) {
                return Err(format!("{name} has no value for some patients"));
            }
            table.names.push(name.clone());
            table.values.push(v.to_vec());
        }
        Ok(Network {
            links: partial_correlations(&table.values, how.gamma),
            parts: vec![(0..table.names.len()).collect()],
            weakest: how.weakest,
            table,
            followed_volume: 0,
            unusable: 0,
        })
    }

    /// The names of the features in part `part`, counted from 1.
    pub fn names(&self, part: usize) -> Vec<&str> {
        let part = self.parts.get(part.wrapping_sub(1));
        part.into_iter()
            .flatten()
            .map(|f| self.table.names[*f].as_str())
            .collect()
    }

    /// Every patient by the features of part `part`, and that part's links.
    fn people(&self, part: usize, scale: Scale) -> Option<(Vec<Vec<f64>>, Links)> {
        let part = self.parts.get(part.wrapping_sub(1))?;
        let columns: Vec<Vec<f64>> = part
            .iter()
            .map(|f| scaled(&self.table.values[*f], scale))
            .collect();
        let patients = columns.first()?.len();
        let people = (0..patients)
            .map(|p| columns.iter().map(|c| c[p]).collect())
            .collect();
        let links = part
            .iter()
            .map(|i| {
                (0..part.len())
                    .filter(|j| linked(&self.links, self.weakest, *i, part[*j]))
                    .collect()
            })
            .collect();
        Some((people, links))
    }

    /// The feature of part `part` whose values lie furthest apart, which
    /// weighs most when patients are compared.
    pub fn widest(&self, part: usize, scale: Scale) -> Option<String> {
        let apart = |f: &usize| {
            let v = scaled(&self.table.values[*f], scale);
            let mean = v.iter().sum::<f64>() / v.len() as f64;
            v.iter().map(|x| (x - mean).abs()).sum::<f64>()
        };
        let part = self.parts.get(part.wrapping_sub(1))?;
        let f = part.iter().max_by(|a, b| apart(a).total_cmp(&apart(b)))?;
        Some(self.table.names[*f].clone())
    }

    /// Put the patients in `k` groups by part `part`.
    pub fn group(&self, part: usize, k: usize, scale: Scale) -> Option<(Vec<usize>, f64)> {
        let (people, links) = self.people(part, scale)?;
        let far = |a: &[f64], b: &[f64]| distance(a, b, &links);
        let groups = k_means(&people, k, far)?;
        let tightness = silhouette(&people, &groups, far)?;
        Some((groups, tightness))
    }
}

fn scaled(v: &[f64], scale: Scale) -> Vec<f64> {
    let low = v.iter().copied().fold(f64::INFINITY, f64::min);
    let high = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if scale == Scale::OnlyNegative && low >= 0.0 {
        return v.to_vec();
    }
    let range = if high > low { high - low } else { 1.0 };
    v.iter().map(|x| (x - low) / range).collect()
}

/// Number the groups by how often people die in them, 0 for the least: a
/// group's deaths over the time its people were followed.
pub fn by_risk(groups: &[usize], followed: &[Followed]) -> Vec<usize> {
    let k = groups.iter().max().map_or(0, |m| m + 1);
    let mut rate = vec![(0.0, 0.0); k];
    for (g, (time, died)) in groups.iter().zip(followed) {
        rate[*g].0 += f64::from(u8::from(*died));
        rate[*g].1 += time;
    }
    let of = |g: &usize| rate[*g].0 / rate[*g].1.max(f64::MIN_POSITIVE);
    let mut order: Vec<usize> = (0..k).collect();
    order.sort_by(|a, b| of(a).total_cmp(&of(b)));
    groups
        .iter()
        .map(|g| order.iter().position(|o| o == g).unwrap_or(0))
        .collect()
}

/// One way to group the patients and how the groups fared.
#[derive(Debug, Clone, PartialEq)]
pub struct Tried {
    pub what: String,
    /// How many patients in each group, fewest deaths first.
    pub sizes: Vec<usize>,
    /// See [`silhouette`].
    pub silhouette: Option<f64>,
    /// The log-rank test between the groups.
    pub p: Option<f64>,
    /// For two groups only.
    pub hazard: Option<Hazard>,
    /// How far it agrees with the study's own grouping: see [`agreement`].
    pub agreement: Option<f64>,
    pub groups: Vec<usize>,
}

/// Hold a grouping against survival.
pub fn tried(
    what: String,
    groups: &[usize],
    silhouette: Option<f64>,
    followed: &[Followed],
    main: Option<&[usize]>,
) -> Tried {
    let groups = by_risk(groups, followed);
    let k = groups.iter().max().map_or(0, |m| m + 1);
    let split = split(&groups, followed, k);
    Tried {
        what,
        sizes: split.iter().map(Vec::len).collect(),
        silhouette,
        p: log_rank(&split),
        hazard: match &split[..] {
            [low, high] => hazard_ratio(high, low),
            _ => None,
        },
        agreement: main.and_then(|m| agreement(m, &groups)),
        groups,
    }
}

/// The follow-up of each group's patients.
pub fn split(groups: &[usize], followed: &[Followed], k: usize) -> Vec<Vec<Followed>> {
    let mut out = vec![Vec::new(); k];
    for (g, f) in groups.iter().zip(followed) {
        out[*g].push(*f);
    }
    out
}

/// Two groups by tumour volume alone: the larger half against the smaller.
pub fn by_volume(volume: &[f64], larger: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..volume.len()).collect();
    order.sort_by(|a, b| volume[*b].total_cmp(&volume[*a]));
    let mut out = vec![0; volume.len()];
    for p in order.into_iter().take(larger) {
        out[p] = 1;
    }
    out
}

/// How one variable differs between the low-risk and the high-risk group.
#[derive(Debug, Clone, PartialEq)]
pub struct Difference {
    pub what: String,
    /// The mean in each group, or how many patients have each category.
    pub low: String,
    pub high: String,
    pub p: Option<f64>,
    /// The false-discovery rate among the variables tested with it.
    pub q: Option<f64>,
}

/// A number with three figures, or all of its whole part.
pub fn short(x: f64) -> String {
    let whole = if x == 0.0 {
        0.0
    } else {
        x.abs().log10().floor()
    };
    format!("{x:.*}", (2.0 - whole).clamp(0.0, 6.0) as usize)
}

/// Compare a number between the groups by Welch's t-test. Patients without a
/// value are passed over.
pub fn number(what: &str, values: &[Option<f64>], groups: &[usize]) -> Difference {
    let of = |g: usize| -> Vec<f64> {
        let mine = values.iter().zip(groups).filter(|(_, x)| **x == g);
        mine.filter_map(|(v, _)| *v).collect()
    };
    let (low, high) = (of(0), of(1));
    let mean = |v: &[f64]| match v {
        [] => String::new(),
        v => short(v.iter().sum::<f64>() / v.len() as f64),
    };
    Difference {
        what: what.to_owned(),
        low: mean(&low),
        high: mean(&high),
        p: t_test(&low, &high).map(|t| t.p),
        q: None,
    }
}

/// Compare categories between the groups by Fisher's exact test. Patients
/// with an empty category are passed over.
pub fn category(what: &str, values: &[&str], groups: &[usize]) -> Difference {
    let mut table: BTreeMap<&str, [usize; 2]> = BTreeMap::new();
    for (v, g) in values.iter().zip(groups).filter(|(v, _)| !v.is_empty()) {
        table.entry(v).or_default()[*g] += 1;
    }
    let counts: Vec<[usize; 2]> = table.values().copied().collect();
    let say = |g: usize| {
        let each: Vec<String> = table.iter().map(|(v, n)| format!("{v} {}", n[g])).collect();
        each.join(", ")
    };
    Difference {
        what: what.to_owned(),
        low: say(0),
        high: say(1),
        p: fisher_exact(&counts),
        q: None,
    }
}

/// Fill in the false-discovery rates of variables tested together.
pub fn correct(all: &mut [Difference]) {
    let p: Vec<f64> = all.iter().filter_map(|d| d.p).collect();
    let q = false_discovery(&p);
    for (d, q) in all.iter_mut().filter(|d| d.p.is_some()).zip(q) {
        d.q = Some(q);
    }
}
