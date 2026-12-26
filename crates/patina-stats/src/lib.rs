//! Agreement statistics for reader studies, and tests that compare groups
//! of patients ([`compare`], [`survival`]).
//!
//! Small, dependency-free implementations of the numbers a reader study
//! reports: Cohen's and weighted kappa, Fleiss' kappa, Krippendorff's
//! alpha, intraclass correlation, Bland-Altman limits, accuracy against a
//! reference, ROC AUC, point matching and bootstrap intervals. Each
//! function follows the textbook definition named in its docs, and the
//! tests check them against values from established packages (scikit-learn,
//! pingouin, `krippendorff`), so a study's export can be re-checked in R or
//! Python and give the same answer.
//!
//! Functions return `None` when a statistic is undefined for the data (no
//! pairs, or no variation to compare against), rather than `NaN`.

pub mod compare;
pub mod survival;

/// Fraction of pairs whose two labels are equal.
pub fn percent_agreement<T: PartialEq>(pairs: &[(T, T)]) -> Option<f64> {
    if pairs.is_empty() {
        return None;
    }
    Some(pairs.iter().filter(|(a, b)| a == b).count() as f64 / pairs.len() as f64)
}

/// How disagreements between ordered categories are weighted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weights {
    /// Every disagreement counts the same: Cohen's kappa.
    None,
    /// Weight |i - j|.
    Linear,
    /// Weight (i - j)²; the usual choice for grades.
    Quadratic,
}

impl Weights {
    fn of(self, i: usize, j: usize) -> f64 {
        let d = i.abs_diff(j) as f64;
        match self {
            Weights::None => f64::from(u8::from(i != j)),
            Weights::Linear => d,
            Weights::Quadratic => d * d,
        }
    }
}

/// Cohen's kappa (`Weights::None`) or weighted kappa for two readers'
/// labels `0..k` on the same items, as `sklearn.metrics.cohen_kappa_score`.
/// `None` when there are no pairs or chance disagreement is zero (both
/// readers used one and the same label for everything).
pub fn weighted_kappa(pairs: &[(usize, usize)], k: usize, w: Weights) -> Option<f64> {
    if pairs.is_empty() || k == 0 {
        return None;
    }
    let n = pairs.len() as f64;
    let mut obs = vec![0.0; k * k];
    let mut ra = vec![0.0; k];
    let mut rb = vec![0.0; k];
    for &(a, b) in pairs {
        if a >= k || b >= k {
            return None;
        }
        obs[a * k + b] += 1.0;
        ra[a] += 1.0;
        rb[b] += 1.0;
    }
    let (mut o, mut e) = (0.0, 0.0);
    for i in 0..k {
        for j in 0..k {
            let wij = w.of(i, j);
            o += wij * obs[i * k + j] / n;
            e += wij * ra[i] * rb[j] / (n * n);
        }
    }
    if e.abs() < 1e-12 {
        return None;
    }
    Some(1.0 - o / e)
}

/// Cohen's kappa for labels of any ordered type.
pub fn cohen_kappa<T: Ord + Clone>(pairs: &[(T, T)]) -> Option<f64> {
    let mut labels: Vec<T> = pairs
        .iter()
        .flat_map(|(a, b)| [a.clone(), b.clone()])
        .collect();
    labels.sort();
    labels.dedup();
    let idx = |t: &T| labels.binary_search(t).expect("label");
    let p: Vec<(usize, usize)> = pairs.iter().map(|(a, b)| (idx(a), idx(b))).collect();
    weighted_kappa(&p, labels.len(), Weights::None)
}

/// Fleiss' kappa. `counts[i][j]` is how many raters put item `i` in
/// category `j`; every item needs the same number of raters (at least 2).
pub fn fleiss_kappa(counts: &[Vec<usize>]) -> Option<f64> {
    let n_items = counts.len();
    if n_items == 0 {
        return None;
    }
    let raters: usize = counts[0].iter().sum();
    if raters < 2 || counts.iter().any(|r| r.iter().sum::<usize>() != raters) {
        return None;
    }
    let k = counts[0].len();
    let nf = n_items as f64;
    let rf = raters as f64;
    let mut pj = vec![0.0; k];
    let mut pbar = 0.0;
    for row in counts {
        let mut s = 0.0;
        for (j, &c) in row.iter().enumerate() {
            pj[j] += c as f64 / (nf * rf);
            s += (c * c) as f64;
        }
        pbar += (s - rf) / (rf * (rf - 1.0)) / nf;
    }
    let pe: f64 = pj.iter().map(|p| p * p).sum();
    if (1.0 - pe).abs() < 1e-12 {
        return None;
    }
    Some((pbar - pe) / (1.0 - pe))
}

/// The difference function for Krippendorff's alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Categories: any difference counts 1.
    Nominal,
    /// Numbers: squared difference.
    Interval,
}

/// Krippendorff's alpha. `units[u]` holds each coder's value for unit `u`,
/// `None` where that coder gave none; units with fewer than two values are
/// skipped. Values are category codes for `Nominal`. Matches the
/// `krippendorff` Python package.
pub fn krippendorff_alpha(units: &[Vec<Option<f64>>], level: Level) -> Option<f64> {
    let delta = |a: f64, b: f64| match level {
        Level::Nominal => f64::from(u8::from((a - b).abs() > 1e-12)),
        Level::Interval => (a - b) * (a - b),
    };
    let pairable: Vec<Vec<f64>> = units
        .iter()
        .map(|u| u.iter().filter_map(|v| *v).collect::<Vec<f64>>())
        .filter(|u| u.len() >= 2)
        .collect();
    let n: f64 = pairable.iter().map(|u| u.len() as f64).sum();
    if n < 2.0 {
        return None;
    }
    let mut d_o = 0.0;
    for u in &pairable {
        let m = u.len() as f64;
        let mut s = 0.0;
        for (i, a) in u.iter().enumerate() {
            for (j, b) in u.iter().enumerate() {
                if i != j {
                    s += delta(*a, *b);
                }
            }
        }
        d_o += s / (m - 1.0);
    }
    d_o /= n;
    let all: Vec<f64> = pairable.iter().flatten().copied().collect();
    let mut d_e = 0.0;
    for (i, a) in all.iter().enumerate() {
        for (j, b) in all.iter().enumerate() {
            if i != j {
                d_e += delta(*a, *b);
            }
        }
    }
    d_e /= n * (n - 1.0);
    if d_e.abs() < 1e-12 {
        return None;
    }
    Some(1.0 - d_o / d_e)
}

/// Intraclass correlations for `x[item][rater]` (a complete table), as
/// Shrout and Fleiss (1979) and `pingouin.intraclass_corr`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Icc {
    /// ICC(2,1): two-way random effects, absolute agreement, one rater.
    pub icc2_1: f64,
    /// ICC(3,1): two-way mixed effects, consistency, one rater.
    pub icc3_1: f64,
    /// ICC(2,k): as ICC(2,1) for the mean of the k raters.
    pub icc2_k: f64,
    pub items: usize,
    pub raters: usize,
}

/// See [`Icc`]. `None` with fewer than two items or raters, a ragged
/// table, or no variance.
pub fn icc(x: &[Vec<f64>]) -> Option<Icc> {
    let n = x.len();
    let k = x.first()?.len();
    if n < 2 || k < 2 || x.iter().any(|r| r.len() != k) {
        return None;
    }
    let (nf, kf) = (n as f64, k as f64);
    let grand = x.iter().flatten().sum::<f64>() / (nf * kf);
    let row_means: Vec<f64> = x.iter().map(|r| r.iter().sum::<f64>() / kf).collect();
    let col_means: Vec<f64> = (0..k)
        .map(|j| x.iter().map(|r| r[j]).sum::<f64>() / nf)
        .collect();
    let ssr: f64 = row_means.iter().map(|m| (m - grand).powi(2)).sum::<f64>() * kf;
    let ssc: f64 = col_means.iter().map(|m| (m - grand).powi(2)).sum::<f64>() * nf;
    let sst: f64 = x.iter().flatten().map(|v| (v - grand).powi(2)).sum();
    let sse = sst - ssr - ssc;
    let msr = ssr / (nf - 1.0);
    let msc = ssc / (kf - 1.0);
    let mse = sse / ((nf - 1.0) * (kf - 1.0));
    let d21 = msr + (kf - 1.0) * mse + kf * (msc - mse) / nf;
    let d31 = msr + (kf - 1.0) * mse;
    let d2k = msr + (msc - mse) / nf;
    if d21.abs() < 1e-300 || d31.abs() < 1e-300 || d2k.abs() < 1e-300 {
        return None;
    }
    Some(Icc {
        icc2_1: (msr - mse) / d21,
        icc3_1: (msr - mse) / d31,
        icc2_k: (msr - mse) / d2k,
        items: n,
        raters: k,
    })
}

/// Bland-Altman agreement between two paired measurements.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlandAltman {
    pub n: usize,
    /// Mean of `a - b`.
    pub bias: f64,
    /// Sample standard deviation of `a - b`.
    pub sd: f64,
    /// `bias ∓ 1.96 sd`.
    pub lower: f64,
    pub upper: f64,
    /// Root mean squared difference.
    pub rmsd: f64,
}

pub fn bland_altman(pairs: &[(f64, f64)]) -> Option<BlandAltman> {
    let n = pairs.len();
    if n < 2 {
        return None;
    }
    let d: Vec<f64> = pairs.iter().map(|(a, b)| a - b).collect();
    let bias = d.iter().sum::<f64>() / n as f64;
    let sd = (d.iter().map(|x| (x - bias).powi(2)).sum::<f64>() / (n as f64 - 1.0)).sqrt();
    let rmsd = (d.iter().map(|x| x * x).sum::<f64>() / n as f64).sqrt();
    Some(BlandAltman {
        n,
        bias,
        sd,
        lower: bias - 1.96 * sd,
        upper: bias + 1.96 * sd,
        rmsd,
    })
}

/// A 2 × 2 table of calls against a reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Confusion {
    pub tp: usize,
    pub fp: usize,
    pub tn: usize,
    pub fn_: usize,
}

impl Confusion {
    pub fn from_pairs(pairs: &[(bool, bool)]) -> Self {
        let mut c = Confusion::default();
        for &(call, truth) in pairs {
            match (call, truth) {
                (true, true) => c.tp += 1,
                (true, false) => c.fp += 1,
                (false, false) => c.tn += 1,
                (false, true) => c.fn_ += 1,
            }
        }
        c
    }

    fn ratio(a: usize, b: usize) -> Option<f64> {
        (a + b > 0).then(|| a as f64 / (a + b) as f64)
    }

    pub fn sensitivity(&self) -> Option<f64> {
        Self::ratio(self.tp, self.fn_)
    }
    pub fn specificity(&self) -> Option<f64> {
        Self::ratio(self.tn, self.fp)
    }
    pub fn precision(&self) -> Option<f64> {
        Self::ratio(self.tp, self.fp)
    }
    pub fn accuracy(&self) -> Option<f64> {
        Self::ratio(self.tp + self.tn, self.fp + self.fn_)
    }
    /// F1 = 2TP / (2TP + FP + FN).
    pub fn f1(&self) -> Option<f64> {
        f1(self.tp, self.fp, self.fn_)
    }
}

/// F1 from matched counts: 2TP / (2TP + FP + FN).
pub fn f1(tp: usize, fp: usize, fn_: usize) -> Option<f64> {
    let d = 2 * tp + fp + fn_;
    (d > 0).then_some(2.0 * tp as f64 / d as f64)
}

/// Area under the ROC curve for scores against a binary truth, by the
/// Mann-Whitney statistic (ties count a half). `None` without both classes.
pub fn auc(scores: &[(f64, bool)]) -> Option<f64> {
    let pos: Vec<f64> = scores.iter().filter(|s| s.1).map(|s| s.0).collect();
    let neg: Vec<f64> = scores.iter().filter(|s| !s.1).map(|s| s.0).collect();
    if pos.is_empty() || neg.is_empty() {
        return None;
    }
    let mut s = 0.0;
    for p in &pos {
        for q in &neg {
            s += if p > q {
                1.0
            } else if p == q {
                0.5
            } else {
                0.0
            };
        }
    }
    Some(s / (pos.len() * neg.len()) as f64)
}

/// Match two point sets one to one, closest pairs first, accepting pairs
/// no further apart than `radius`. Returns `(matches, only_in_a,
/// only_in_b)` with matches as index pairs. This greedy matching is the
/// usual one for mitosis and cell-detection challenges.
pub fn match_points(
    a: &[(f64, f64)],
    b: &[(f64, f64)],
    radius: f64,
) -> (Vec<(usize, usize)>, usize, usize) {
    let r2 = radius * radius;
    let mut cand = Vec::new();
    for (i, p) in a.iter().enumerate() {
        for (j, q) in b.iter().enumerate() {
            let d = (p.0 - q.0).powi(2) + (p.1 - q.1).powi(2);
            if d <= r2 {
                cand.push((d, i, j));
            }
        }
    }
    cand.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));
    let mut ua = vec![false; a.len()];
    let mut ub = vec![false; b.len()];
    let mut m = Vec::new();
    for (_, i, j) in cand {
        if !ua[i] && !ub[j] {
            ua[i] = true;
            ub[j] = true;
            m.push((i, j));
        }
    }
    let n = m.len();
    (m, a.len() - n, b.len() - n)
}

/// A small, seedable random number generator (SplitMix64), so randomised
/// case orders and bootstrap intervals are the same on every machine.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `0..n` (n > 0), without modulo bias.
    pub fn below(&mut self, n: usize) -> usize {
        let n = n as u64;
        let zone = u64::MAX - (u64::MAX % n);
        loop {
            let v = self.next_u64();
            if v < zone {
                return (v % n) as usize;
            }
        }
    }

    /// Fisher-Yates shuffle.
    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = self.below(i + 1);
            v.swap(i, j);
        }
    }
}

/// A seed from a text, such as `"<study seed>/<reader>"` (FNV-1a).
pub fn seed_of(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

/// A percentile bootstrap interval: `stat` is evaluated on `reps`
/// resamples (with replacement) of the indices `0..n`; resamples where it
/// is undefined are skipped. Returns `(lower, upper)` for the central
/// `level` (such as 0.95), or `None` if too few resamples were defined.
pub fn bootstrap_ci(
    n: usize,
    reps: usize,
    seed: u64,
    level: f64,
    stat: impl Fn(&[usize]) -> Option<f64>,
) -> Option<(f64, f64)> {
    if n == 0 || reps == 0 {
        return None;
    }
    let mut rng = Rng::new(seed);
    let mut idx = vec![0; n];
    let mut vals = Vec::with_capacity(reps);
    for _ in 0..reps {
        for v in idx.iter_mut() {
            *v = rng.below(n);
        }
        if let Some(s) = stat(&idx).filter(|s| s.is_finite()) {
            vals.push(s);
        }
    }
    if vals.len() < reps / 2 {
        return None;
    }
    vals.sort_by(f64::total_cmp);
    let q = |p: f64| {
        let pos = p * (vals.len() - 1) as f64;
        let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
        vals[lo] + (vals[hi] - vals[lo]) * (pos - lo as f64)
    };
    let a = (1.0 - level) / 2.0;
    Some((q(a), q(1.0 - a)))
}

/// Mean of the defined values, `None` if there are none.
pub fn mean(values: impl IntoIterator<Item = Option<f64>>) -> Option<f64> {
    let (s, n) = values
        .into_iter()
        .flatten()
        .filter(|v| v.is_finite())
        .fold((0.0, 0usize), |(s, n), v| (s + v, n + 1));
    (n > 0).then_some(s / n as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    // Reference values below come from scikit-learn 1.x, pingouin and the
    // `krippendorff` package on the same data (see docs/studies.md).

    #[test]
    fn kappas_match_sklearn() {
        let a = [0, 1, 2, 2, 1, 0, 3, 3, 2, 1, 0, 2];
        let b = [0, 2, 2, 1, 1, 0, 3, 2, 2, 1, 1, 2];
        let p: Vec<(usize, usize)> = a.iter().copied().zip(b.iter().copied()).collect();
        close(
            weighted_kappa(&p, 4, Weights::None).unwrap(),
            0.538_461_538_461_538_5,
        );
        close(
            weighted_kappa(&p, 4, Weights::Linear).unwrap(),
            0.684_210_526_315_789_5,
        );
        close(
            weighted_kappa(&p, 4, Weights::Quadratic).unwrap(),
            0.816_793_893_129_771,
        );
        close(cohen_kappa(&p).unwrap(), 0.538_461_538_461_538_5);
        assert_eq!(weighted_kappa(&[(1, 1), (1, 1)], 2, Weights::None), None);
    }

    #[test]
    fn fleiss_matches_wikipedia_example() {
        // The worked example on Wikipedia's "Fleiss' kappa" page: 10 items,
        // 14 raters, 5 categories, kappa 0.210.
        let t = vec![
            vec![0, 0, 0, 0, 14],
            vec![0, 2, 6, 4, 2],
            vec![0, 0, 3, 5, 6],
            vec![0, 3, 9, 2, 0],
            vec![2, 2, 8, 1, 1],
            vec![7, 7, 0, 0, 0],
            vec![3, 2, 6, 3, 0],
            vec![2, 5, 3, 2, 2],
            vec![6, 5, 2, 1, 0],
            vec![0, 2, 2, 3, 7],
        ];
        let k = fleiss_kappa(&t).unwrap();
        assert!((k - 0.210).abs() < 5e-4, "{k}");
    }

    #[test]
    fn icc_matches_shrout_fleiss() {
        // Shrout and Fleiss (1979), table 2: 6 targets, 4 judges.
        let x = vec![
            vec![9.0, 2.0, 5.0, 8.0],
            vec![6.0, 1.0, 3.0, 2.0],
            vec![8.0, 4.0, 6.0, 8.0],
            vec![7.0, 1.0, 2.0, 6.0],
            vec![10.0, 5.0, 6.0, 9.0],
            vec![6.0, 2.0, 4.0, 7.0],
        ];
        let r = icc(&x).unwrap();
        assert!((r.icc2_1 - 0.29).abs() < 5e-3, "{}", r.icc2_1);
        assert!((r.icc3_1 - 0.71).abs() < 5e-3, "{}", r.icc3_1);
        assert!((r.icc2_k - 0.62).abs() < 5e-3, "{}", r.icc2_k);
    }

    #[test]
    fn krippendorff_matches_package() {
        // Krippendorff's own reliability-data example (4 coders, 12 units,
        // missing values), as in the `krippendorff` package's README.
        let raw: [[Option<f64>; 12]; 4] = [
            [
                Some(1.),
                Some(2.),
                Some(3.),
                Some(3.),
                Some(2.),
                Some(1.),
                Some(4.),
                Some(1.),
                Some(2.),
                None,
                None,
                None,
            ],
            [
                Some(1.),
                Some(2.),
                Some(3.),
                Some(3.),
                Some(2.),
                Some(2.),
                Some(4.),
                Some(1.),
                Some(2.),
                Some(5.),
                None,
                Some(3.),
            ],
            [
                None,
                Some(3.),
                Some(3.),
                Some(3.),
                Some(2.),
                Some(3.),
                Some(4.),
                Some(2.),
                Some(2.),
                Some(5.),
                Some(1.),
                None,
            ],
            [
                Some(1.),
                Some(2.),
                Some(3.),
                Some(3.),
                Some(2.),
                Some(4.),
                Some(4.),
                Some(1.),
                Some(2.),
                Some(5.),
                Some(1.),
                None,
            ],
        ];
        let units: Vec<Vec<Option<f64>>> = (0..12)
            .map(|u| raw.iter().map(|c| c[u]).collect())
            .collect();
        let nominal = krippendorff_alpha(&units, Level::Nominal).unwrap();
        let interval = krippendorff_alpha(&units, Level::Interval).unwrap();
        assert!((nominal - 0.743).abs() < 5e-4, "{nominal}");
        assert!((interval - 0.849).abs() < 5e-4, "{interval}");
    }

    #[test]
    fn bland_altman_auc_and_points() {
        let ba = bland_altman(&[(1.0, 2.0), (2.0, 2.0), (3.0, 5.0)]).unwrap();
        close(ba.bias, -1.0);
        close(ba.sd, 1.0);
        close(ba.rmsd, (5.0f64 / 3.0).sqrt());
        close(
            auc(&[(0.1, false), (0.4, false), (0.35, true), (0.8, true)]).unwrap(),
            0.75,
        );
        let (m, oa, ob) = match_points(
            &[(0.0, 0.0), (10.0, 0.0), (50.0, 50.0)],
            &[(1.0, 0.0), (9.0, 0.0), (100.0, 0.0)],
            3.0,
        );
        assert_eq!(m, vec![(0, 0), (1, 1)]);
        assert_eq!((oa, ob), (1, 1));
        close(f1(2, 1, 1).unwrap(), 2.0 / 3.0);
        let c =
            Confusion::from_pairs(&[(true, true), (false, true), (false, false), (true, false)]);
        close(c.sensitivity().unwrap(), 0.5);
        close(c.accuracy().unwrap(), 0.5);
    }

    #[test]
    fn rng_and_bootstrap_are_reproducible() {
        let mut a = (0..20).collect::<Vec<_>>();
        let mut b = a.clone();
        Rng::new(seed_of("study/alice")).shuffle(&mut a);
        Rng::new(seed_of("study/alice")).shuffle(&mut b);
        assert_eq!(a, b);
        assert_ne!(a, (0..20).collect::<Vec<_>>());
        let data: Vec<f64> = (0..50).map(f64::from).collect();
        let ci = bootstrap_ci(data.len(), 500, 7, 0.95, |idx| {
            mean(idx.iter().map(|&i| Some(data[i])))
        })
        .unwrap();
        assert!(
            ci.0 < 24.5 && ci.1 > 24.5 && ci.0 > 15.0 && ci.1 < 34.0,
            "{ci:?}"
        );
    }
}
