//! Sorting patients into groups that are alike: k-means, with any distance.

use patina_stats::Rng;

/// How many random starts are tried; the tightest grouping is kept.
const STARTS: usize = 50;
const MOST_ROUNDS: usize = 200;

/// The group, from 0, of each of `people` when they are put in `k`. The same
/// input always gives the same groups. `None` for fewer people than groups.
pub fn k_means(
    people: &[Vec<f64>],
    k: usize,
    distance: impl Fn(&[f64], &[f64]) -> f64,
) -> Option<Vec<usize>> {
    if k == 0 || people.len() < k {
        return None;
    }
    let mut rng = Rng::new(20_251_066);
    let mut best: Option<(f64, Vec<usize>)> = None;
    for _ in 0..STARTS {
        let (work, groups) = once(people, k, &distance, &mut rng);
        if best.as_ref().is_none_or(|b| work < b.0) {
            best = Some((work, groups));
        }
    }
    best.map(|b| b.1)
}

fn once(
    people: &[Vec<f64>],
    k: usize,
    distance: &impl Fn(&[f64], &[f64]) -> f64,
    rng: &mut Rng,
) -> (f64, Vec<usize>) {
    // Start from people far apart: each next one with a chance that grows
    // with its distance from those chosen (k-means++).
    let mut centres = vec![people[rng.below(people.len())].clone()];
    while centres.len() < k {
        let near: Vec<f64> = people
            .iter()
            .map(|p| {
                centres
                    .iter()
                    .map(|c| distance(p, c))
                    .fold(f64::INFINITY, f64::min)
            })
            .collect();
        let all: f64 = near.iter().sum();
        let mut left = rng.next_u64() as f64 / u64::MAX as f64 * all;
        let next = near.iter().position(|d| {
            left -= d;
            left <= 0.0
        });
        centres.push(people[next.unwrap_or(people.len() - 1)].clone());
    }
    let mut groups = vec![usize::MAX; people.len()];
    let mut work = f64::INFINITY;
    for _ in 0..MOST_ROUNDS {
        let mut now = Vec::with_capacity(people.len());
        let mut sum = 0.0;
        for p in people {
            let near = centres.iter().map(|c| distance(p, c)).enumerate();
            let (g, d) = near.min_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((0, 0.0));
            now.push(g);
            sum += d;
        }
        let same = now == groups;
        groups = now;
        work = sum;
        if same {
            break;
        }
        for (g, c) in centres.iter_mut().enumerate() {
            let of: Vec<&Vec<f64>> = people
                .iter()
                .zip(&groups)
                .filter(|(_, x)| **x == g)
                .map(|(p, _)| p)
                .collect();
            if of.is_empty() {
                continue;
            }
            for (i, v) in c.iter_mut().enumerate() {
                *v = of.iter().map(|p| p[i]).sum::<f64>() / of.len() as f64;
            }
        }
    }
    (work, groups)
}

/// The mean silhouette: 1 where groups are tight and apart, 0 where they run
/// into each other. `None` for a single group.
pub fn silhouette(
    people: &[Vec<f64>],
    groups: &[usize],
    distance: impl Fn(&[f64], &[f64]) -> f64,
) -> Option<f64> {
    let k = groups.iter().max()? + 1;
    let mut size = vec![0usize; k];
    groups.iter().for_each(|g| size[*g] += 1);
    if size.iter().filter(|n| **n > 0).count() < 2 {
        return None;
    }
    let mut to = vec![vec![0.0; k]; people.len()];
    for i in 0..people.len() {
        for j in 0..i {
            let d = distance(&people[i], &people[j]);
            to[i][groups[j]] += d;
            to[j][groups[i]] += d;
        }
    }
    let each = to.iter().zip(groups).map(|(to, &own)| {
        if size[own] == 1 {
            return 0.0;
        }
        let a = to[own] / (size[own] - 1) as f64;
        let b = (0..k)
            .filter(|g| *g != own && size[*g] > 0)
            .map(|g| to[g] / size[g] as f64)
            .fold(f64::INFINITY, f64::min);
        if a.max(b) > 0.0 {
            (b - a) / a.max(b)
        } else {
            0.0
        }
    });
    Some(each.sum::<f64>() / people.len() as f64)
}

/// How much two groupings of the same people agree, whatever the groups are
/// called: 1 for the same, about 0 for chance (the adjusted Rand index).
pub fn agreement(a: &[usize], b: &[usize]) -> Option<f64> {
    if a.len() != b.len() || a.len() < 2 {
        return None;
    }
    let pairs = |n: f64| n * (n - 1.0) / 2.0;
    let (ka, kb) = (a.iter().max()? + 1, b.iter().max()? + 1);
    let mut both = vec![vec![0.0; kb]; ka];
    a.iter().zip(b).for_each(|(x, y)| both[*x][*y] += 1.0);
    let index: f64 = both.iter().flatten().map(|n| pairs(*n)).sum();
    let rows: f64 = both.iter().map(|r| pairs(r.iter().sum())).sum();
    let cols: f64 = (0..kb)
        .map(|j| pairs(both.iter().map(|r| r[j]).sum()))
        .sum();
    let chance = rows * cols / pairs(a.len() as f64);
    let top = (rows + cols) / 2.0;
    (top != chance).then_some((index - chance) / (top - chance))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apart(a: &[f64], b: &[f64]) -> f64 {
        a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum()
    }

    #[test]
    fn two_clumps_are_two_groups() {
        let people: Vec<Vec<f64>> = [1.0, 1.2, 0.9, 5.0, 5.3, 4.8, 1.1]
            .map(|v| vec![v, 2.0 * v])
            .to_vec();
        let g = k_means(&people, 2, apart).unwrap();
        assert_eq!(agreement(&g, &[0, 0, 0, 1, 1, 1, 0]), Some(1.0));
        assert!(silhouette(&people, &g, apart).unwrap() > 0.9);
        assert_eq!(silhouette(&people, &[0; 7], apart), None);
        assert_eq!(k_means(&people[..1], 2, apart), None);
    }
}
