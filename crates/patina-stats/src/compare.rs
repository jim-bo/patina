//! Tests that compare groups: Welch's t, Fisher's exact test, Spearman's
//! correlation and the Benjamini-Hochberg correction. Checked against SciPy.

/// ln Γ(x) for x > 0 (Lanczos).
pub(crate) fn ln_gamma(x: f64) -> f64 {
    const C: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    let x = x - 1.0;
    let t = x + 7.5;
    let sum = C[1..]
        .iter()
        .enumerate()
        .fold(C[0], |a, (i, c)| a + c / (x + i as f64 + 1.0));
    0.5 * (2.0 * std::f64::consts::PI).ln() + (x + 0.5) * t.ln() - t + sum.ln()
}

/// The regularised incomplete beta function Iₓ(a, b), by its continued
/// fraction.
fn beta_share(a: f64, b: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    if x > (a + 1.0) / (a + b + 2.0) {
        return 1.0 - beta_share(b, a, 1.0 - x);
    }
    let front =
        (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln()).exp() / a;
    let safe = |v: f64| if v.abs() < 1e-300 { 1e-300 } else { v };
    let (mut c, mut d) = (1.0, 1.0 / safe(1.0 - (a + b) * x / (a + 1.0)));
    let mut f = d;
    for m in 1..500 {
        let m = f64::from(m);
        let even = m * (b - m) * x / ((a + 2.0 * m - 1.0) * (a + 2.0 * m));
        let odd = -(a + m) * (a + b + m) * x / ((a + 2.0 * m) * (a + 2.0 * m + 1.0));
        let before = f;
        for k in [even, odd] {
            d = 1.0 / safe(1.0 + k * d);
            c = safe(1.0 + k / c);
            f *= c * d;
        }
        if (f - before).abs() < 1e-15 * f.abs() {
            break;
        }
    }
    front * f
}

/// How likely chi-squared with `df` degrees of freedom is above `x`.
pub(crate) fn chi2_above(x: f64, df: f64) -> f64 {
    let (a, x) = (df / 2.0, x / 2.0);
    if x <= 0.0 {
        return 1.0;
    }
    let front = (a * x.ln() - x - ln_gamma(a)).exp();
    if x < a + 1.0 {
        let (mut term, mut sum) = (1.0 / a, 1.0 / a);
        for n in 1..1000 {
            term *= x / (a + f64::from(n));
            sum += term;
            if term < sum * 1e-16 {
                break;
            }
        }
        return 1.0 - front * sum;
    }
    let mut b = x + 1.0 - a;
    let (mut c, mut d) = (1e300, 1.0 / b);
    let mut h = d;
    for i in 1..1000 {
        let i = f64::from(i);
        let an = -i * (i - a);
        b += 2.0;
        d = 1.0 / (an * d + b);
        c = b + an / c;
        h *= c * d;
        if (c * d - 1.0).abs() < 1e-15 {
            break;
        }
    }
    front * h
}

/// What a two-sided test gives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Test {
    /// The test's own number: t, or the correlation.
    pub statistic: f64,
    pub p: f64,
}

/// How likely |t| is at least this large by chance, for `df` degrees.
fn t_beyond(t: f64, df: f64) -> f64 {
    beta_share(df / 2.0, 0.5, df / (df + t * t))
}

/// Welch's t-test: do two groups have the same mean? The groups may spread
/// differently. `None` for fewer than two values in a group, or no spread.
pub fn t_test(a: &[f64], b: &[f64]) -> Option<Test> {
    let of = |v: &[f64]| {
        let n = v.len() as f64;
        let m = v.iter().sum::<f64>() / n;
        let var = v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (n - 1.0);
        (n, m, var / n)
    };
    if a.len() < 2 || b.len() < 2 {
        return None;
    }
    let ((na, ma, sa), (nb, mb, sb)) = (of(a), of(b));
    let s = sa + sb;
    if s.is_nan() || s <= 0.0 {
        return None;
    }
    let t = (ma - mb) / s.sqrt();
    let df = s * s / (sa * sa / (na - 1.0) + sb * sb / (nb - 1.0));
    Some(Test {
        statistic: t,
        p: t_beyond(t, df),
    })
}

/// Fisher's exact test of a table of counts, a row for each category and a
/// column for each group: how likely a table is that is no likelier than
/// this one, if category and group have nothing to do with each other.
/// `None` for an empty table.
pub fn fisher_exact(table: &[[usize; 2]]) -> Option<f64> {
    let rows: Vec<usize> = table.iter().map(|r| r[0] + r[1]).collect();
    let left: usize = table.iter().map(|r| r[0]).sum();
    let all: usize = rows.iter().sum();
    if all == 0 {
        return None;
    }
    let ln = |n: usize| ln_gamma(n as f64 + 1.0);
    let choose = |n: usize, k: usize| ln(n) - ln(k) - ln(n - k);
    let of = |firsts: &mut dyn Iterator<Item = usize>| -> f64 {
        rows.iter().zip(firsts).map(|(n, k)| choose(*n, k)).sum()
    };
    let whole = choose(all, left);
    let ours = of(&mut table.iter().map(|r| r[0]));
    // Sum over every way to share `left` among the rows, keeping for each
    // number shared so far the chances that differ.
    fn walk(
        rows: &[usize],
        left: usize,
        so_far: f64,
        f: &mut dyn FnMut(f64),
        c: &dyn Fn(usize, usize) -> f64,
    ) {
        let Some((n, rest)) = rows.split_first() else {
            if left == 0 {
                f(so_far);
            }
            return;
        };
        let room: usize = rest.iter().sum();
        for k in left.saturating_sub(room)..=left.min(*n) {
            walk(rest, left - k, so_far + c(*n, k), f, c);
        }
    }
    let mut p = 0.0;
    walk(
        &rows,
        left,
        0.0,
        &mut |v| {
            if v <= ours + 1e-7 {
                p += (v - whole).exp();
            }
        },
        &choose,
    );
    Some(p.min(1.0))
}

/// Ranks from 1, with ties sharing their mean rank.
pub fn ranks(v: &[f64]) -> Vec<f64> {
    let mut order: Vec<usize> = (0..v.len()).collect();
    order.sort_by(|a, b| v[*a].total_cmp(&v[*b]));
    let mut out = vec![0.0; v.len()];
    let mut i = 0;
    while i < order.len() {
        let mut j = i;
        while j + 1 < order.len() && v[order[j + 1]] == v[order[i]] {
            j += 1;
        }
        for k in &order[i..=j] {
            out[*k] = (i + j) as f64 / 2.0 + 1.0;
        }
        i = j + 1;
    }
    out
}

/// Pearson's correlation. `None` without spread, or for unequal lengths.
pub fn pearson(a: &[f64], b: &[f64]) -> Option<f64> {
    if a.len() != b.len() || a.len() < 2 {
        return None;
    }
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        ab += (x - ma) * (y - mb);
        aa += (x - ma).powi(2);
        bb += (y - mb).powi(2);
    }
    let r = ab / (aa * bb).sqrt();
    r.is_finite().then_some(r)
}

/// Spearman's rank correlation and how likely it is by chance.
pub fn spearman(a: &[f64], b: &[f64]) -> Option<Test> {
    let r = pearson(&ranks(a), &ranks(b))?;
    let df = a.len() as f64 - 2.0;
    let p = if r.abs() >= 1.0 {
        0.0
    } else {
        t_beyond(r * (df / (1.0 - r * r)).sqrt(), df)
    };
    Some(Test { statistic: r, p })
}

/// Benjamini and Hochberg's correction for testing many things at once: for
/// each p, the share of false findings to expect if it and all smaller ones
/// are called findings.
pub fn false_discovery(p: &[f64]) -> Vec<f64> {
    let mut order: Vec<usize> = (0..p.len()).collect();
    order.sort_by(|a, b| p[*b].total_cmp(&p[*a]));
    let n = p.len() as f64;
    let mut least = 1.0f64;
    let mut out = vec![0.0; p.len()];
    for (i, k) in order.into_iter().enumerate() {
        least = least.min(p[k] * n / (n - i as f64));
        out[k] = least;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9 * b.abs().max(1e-3), "{a}, not {b}");
    }

    const A: [f64; 6] = [2.1, 3.4, 1.9, 5.6, 4.4, 3.0];
    const B: [f64; 5] = [4.9, 6.1, 5.2, 7.7, 3.8];

    #[test]
    fn t_as_scipy() {
        let t = t_test(&A, &B).unwrap();
        near(t.statistic, T.0);
        near(t.p, T.1);
        assert_eq!(t_test(&[1.0, 1.0], &[1.0, 1.0]), None);
    }

    #[test]
    fn fisher_as_scipy() {
        near(fisher_exact(&[[43, 45], [8, 21]]).unwrap(), FISHER.0);
        // T stage in Oh et al. 2025, Table 3: p = 0.0010 there.
        let stage = [[1, 4], [13, 39], [28, 16], [6, 5], [3, 2]];
        near(fisher_exact(&stage).unwrap(), FISHER.1);
        assert_eq!(fisher_exact(&[[0, 0]]), None);
    }

    #[test]
    fn spearman_as_scipy() {
        let s = spearman(&A[..5], &B).unwrap();
        near(s.statistic, SPEARMAN.0);
        near(s.p, SPEARMAN.1);
        assert_eq!(ranks(&[3.0, 1.0, 3.0]), [2.5, 1.0, 2.5]);
    }

    #[test]
    fn chi_squared_as_scipy() {
        near(chi2_above(0.5, 1.0), CHI.0);
        near(chi2_above(11.3, 1.0), CHI.1);
        near(chi2_above(7.0, 3.0), CHI.2);
    }

    #[test]
    fn false_discovery_as_scipy() {
        let q = false_discovery(&[0.01, 0.04, 0.03, 0.5]);
        for (a, b) in q.iter().zip([0.04, 0.16 / 3.0, 0.16 / 3.0, 0.5]) {
            near(*a, b);
        }
    }

    // SciPy 1's answers.
    const T: (f64, f64) = (-2.458092771261076, 0.037701542515571944);
    const FISHER: (f64, f64) = (0.05358418370093918, 0.0009699718805017837);
    const SPEARMAN: (f64, f64) = (0.3, 0.623837664781073);
    const CHI: (f64, f64, f64) = (
        0.47950012218695337,
        0.0007750709092456864,
        0.07189777249646509,
    );
}
