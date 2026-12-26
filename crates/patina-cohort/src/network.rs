//! Which features go together: a network with a link between two features
//! that still move together once all the others are accounted for.
//!
//! The method is a Gaussian graphical model: partial correlations, made
//! sparse by the graphical lasso (Friedman, Hastie and Tibshirani,
//! Biostatistics 2008, doi:10.1093/biostatistics/kxm045), with the strength
//! of the penalty chosen by the extended Bayesian information criterion
//! (Foygel and Drton, NeurIPS 2010).

use patina_stats::compare::pearson;

/// A square matrix, row by row.
#[derive(Debug, Clone, PartialEq)]
pub struct Square {
    pub n: usize,
    pub v: Vec<f64>,
}

impl Square {
    fn new(n: usize) -> Self {
        Self {
            n,
            v: vec![0.0; n * n],
        }
    }

    pub fn at(&self, i: usize, j: usize) -> f64 {
        self.v[i * self.n + j]
    }

    fn set(&mut self, i: usize, j: usize, v: f64) {
        self.v[i * self.n + j] = v;
    }

    fn row(&self, i: usize) -> &[f64] {
        &self.v[i * self.n..(i + 1) * self.n]
    }
}

/// The correlation of each pair of `features`, each a list with one value
/// for every patient. A feature without spread correlates with none.
pub fn correlations(features: &[Vec<f64>]) -> Square {
    let mut out = Square::new(features.len());
    for i in 0..features.len() {
        out.set(i, i, 1.0);
        for j in 0..i {
            let r = pearson(&features[i], &features[j]).unwrap_or(0.0);
            out.set(i, j, r);
            out.set(j, i, r);
        }
    }
    out
}

/// A sweep that moves no covariance by more than this share of the typical
/// one is the last.
const CLOSE: f64 = 1e-4;
const MOST_SWEEPS: usize = 200;

/// The graphical lasso: the covariance and its sparse inverse that fit `s`
/// best when links cost `penalty` each. `start` is a covariance to begin
/// from. The diagonal is not penalised.
fn sparse_inverse(
    s: &Square,
    penalty: f64,
    start: &Square,
    betas: &mut Square,
) -> (Square, Square) {
    let n = s.n;
    let mut w = start.clone();
    for i in 0..n {
        w.set(i, i, s.at(i, i));
    }
    let off = |m: &Square| -> f64 {
        let all: f64 = m.v.iter().map(|v| v.abs()).sum();
        let own: f64 = (0..n).map(|i| m.at(i, i).abs()).sum();
        (all - own) / (n * (n - 1)).max(1) as f64
    };
    let close = CLOSE * off(s);
    let mut fit = vec![0.0; n];
    for _ in 0..MOST_SWEEPS {
        let mut moved = 0.0;
        for j in 0..n {
            // Column j of the covariance is a lasso fit of feature j on the
            // others.
            fit.fill(0.0);
            for k in 0..n {
                let b = betas.at(j, k);
                if b != 0.0 {
                    fit.iter_mut().zip(w.row(k)).for_each(|(f, w)| *f += b * w);
                }
            }
            for _ in 0..1000 {
                let mut most = 0.0f64;
                for k in (0..n).filter(|k| *k != j) {
                    let old = betas.at(j, k);
                    let left = s.at(j, k) - fit[k] + w.at(k, k) * old;
                    let new = left.signum() * (left.abs() - penalty).max(0.0) / w.at(k, k);
                    if new != old {
                        betas.set(j, k, new);
                        let d = new - old;
                        fit.iter_mut().zip(w.row(k)).for_each(|(f, w)| *f += d * w);
                        most = most.max(d.abs());
                    }
                }
                if most < close {
                    break;
                }
            }
            for k in (0..n).filter(|k| *k != j) {
                moved += (w.at(j, k) - fit[k]).abs();
                w.set(j, k, fit[k]);
                w.set(k, j, fit[k]);
            }
        }
        if moved / ((n * (n - 1)).max(1) as f64) < close {
            break;
        }
    }
    let mut inverse = Square::new(n);
    for j in 0..n {
        let others = (0..n).filter(|k| *k != j);
        let used: f64 = others.clone().map(|k| w.at(j, k) * betas.at(j, k)).sum();
        let own = 1.0 / (w.at(j, j) - used);
        inverse.set(j, j, own);
        for k in others {
            inverse.set(j, k, -betas.at(j, k) * own);
        }
    }
    // Each pair was fitted twice.
    for i in 0..n {
        for j in 0..i {
            let v = 0.5 * (inverse.at(i, j) + inverse.at(j, i));
            inverse.set(i, j, v);
            inverse.set(j, i, v);
        }
    }
    (w, inverse)
}

/// ln of the determinant, `None` if `m` is not positive definite (Cholesky).
fn ln_det(m: &Square) -> Option<f64> {
    let n = m.n;
    let mut l = Square::new(n);
    let mut out = 0.0;
    for i in 0..n {
        for j in 0..=i {
            let dot: f64 = l.row(i)[..j]
                .iter()
                .zip(&l.row(j)[..j])
                .map(|(a, b)| a * b)
                .sum();
            let left = m.at(i, j) - dot;
            if i == j {
                if left <= 0.0 {
                    return None;
                }
                out += left.ln();
                l.set(i, i, left.sqrt());
            } else {
                let v = left / l.at(j, j);
                l.set(i, j, v);
            }
        }
    }
    Some(out)
}

/// How many penalties are tried, from the one that leaves no link down to a
/// hundredth of it.
const PENALTIES: usize = 100;
const SMALLEST: f64 = 0.01;

/// The partial correlations of `features`, most of them 0, with the penalty
/// that the extended Bayesian information criterion likes best. A larger
/// `gamma` gives fewer links; 0.5 is usual.
pub fn partial_correlations(features: &[Vec<f64>], gamma: f64) -> Square {
    let s = correlations(features);
    let n = s.n;
    let patients = features.first().map_or(0, Vec::len) as f64;
    let mut most = 0.0f64;
    for i in 0..n {
        for j in 0..i {
            most = most.max(s.at(i, j).abs());
        }
    }
    let mut best = (f64::INFINITY, Square::new(n));
    if most == 0.0 {
        return best.1;
    }
    let mut w = s.clone();
    for i in 0..n {
        for j in 0..n {
            if i != j {
                w.set(i, j, 0.0);
            }
        }
    }
    let mut betas = Square::new(n);
    for step in 0..PENALTIES {
        let penalty = most * SMALLEST.powf(step as f64 / (PENALTIES - 1) as f64);
        let (cov, k) = sparse_inverse(&s, penalty, &w, &mut betas);
        w = cov;
        let Some(det) = ln_det(&k) else { continue };
        let fit: f64 = s.v.iter().zip(&k.v).map(|(a, b)| a * b).sum();
        let links = (0..n)
            .map(|i| (0..i).filter(|j| k.at(i, *j) != 0.0).count())
            .sum::<usize>() as f64;
        let score =
            -patients * (det - fit) + links * patients.ln() + 4.0 * links * gamma * (n as f64).ln();
        if score < best.0 {
            best = (score, k);
        }
    }
    let k = best.1;
    let mut out = Square::new(n);
    for i in 0..n {
        for j in 0..n {
            if i != j && k.at(i, j) != 0.0 {
                out.set(i, j, -k.at(i, j) / (k.at(i, i) * k.at(j, j)).sqrt());
            }
        }
    }
    out
}

/// A set of features joined by links, largest set first.
pub type Part = Vec<usize>;

/// The separate parts of the network once links weaker than `weakest` are
/// cut. A feature with no link is in none.
pub fn parts(links: &Square, weakest: f64) -> Vec<Part> {
    let n = links.n;
    let mut seen = vec![false; n];
    let mut out = Vec::new();
    for start in 0..n {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let mut part = vec![start];
        let mut at = 0;
        while at < part.len() {
            let i = part[at];
            for (j, seen) in seen.iter_mut().enumerate() {
                if !*seen && linked(links, weakest, i, j) {
                    *seen = true;
                    part.push(j);
                }
            }
            at += 1;
        }
        if part.len() > 1 {
            part.sort_unstable();
            out.push(part);
        }
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.len()));
    out
}

/// Whether the network joins features `i` and `j` directly.
pub fn linked(links: &Square, weakest: f64, i: usize, j: usize) -> bool {
    i != j && links.at(i, j).abs() >= weakest
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Features in two chains: each is the one before it and some noise.
    fn chains() -> Vec<Vec<f64>> {
        let mut rng = patina_stats::Rng::new(3);
        let mut noise = || {
            (0..12)
                .map(|_| rng.next_u64() as f64 / u64::MAX as f64)
                .sum::<f64>()
                - 6.0
        };
        let mut out: Vec<Vec<f64>> = Vec::new();
        for start in [0, 4] {
            for i in 0..4 {
                let v = (0..400)
                    .map(|p| {
                        let before = if i == 0 { 0.0 } else { out[start + i - 1][p] };
                        before + noise()
                    })
                    .collect();
                out.push(v);
            }
        }
        out
    }

    #[test]
    fn chains_are_told_apart() {
        let links = partial_correlations(&chains(), 0.5);
        assert_eq!(parts(&links, 0.15), [vec![0, 1, 2, 3], vec![4, 5, 6, 7]]);
        // Only neighbours in the chain are linked, though all of it is
        // correlated.
        assert!(linked(&links, 0.15, 0, 1) && linked(&links, 0.15, 1, 2));
        assert!(!linked(&links, 0.15, 0, 2) && !linked(&links, 0.15, 0, 3));
    }

    #[test]
    fn sparse_inverse_as_scikit_learn() {
        let s = Square {
            n: 4,
            v: vec![
                1.0, 0.6, 0.4, 0.1, 0.6, 1.0, 0.5, 0.2, 0.4, 0.5, 1.0, -0.3, 0.1, 0.2, -0.3, 1.0,
            ],
        };
        let want = [
            1.269439, -0.524412, -0.133816, -0.0, -0.524412, 1.37037, -0.366673, -0.12098,
            -0.133816, -0.366673, 1.191444, 0.197698, -0.0, -0.12098, 0.197698, 1.035704,
        ];
        let mut start = Square::new(4);
        (0..4).for_each(|i| start.set(i, i, 1.0));
        let (_, k) = sparse_inverse(&s, 0.15, &start, &mut Square::new(4));
        for (a, b) in k.v.iter().zip(want) {
            assert!((a - b).abs() < 2e-3, "{:?}", k.v);
        }
    }
}
