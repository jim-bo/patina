//! Survival: Kaplan-Meier curves, the log-rank test and the hazard ratio of
//! two groups. Checked against R's `survival` through lifelines.

use crate::compare::chi2_above;

/// One person: how long they were followed, and whether they died then
/// (true) or were last known alive (false).
pub type Followed = (f64, bool);

/// A step of a Kaplan-Meier curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    pub time: f64,
    /// Share alive from here on.
    pub alive: f64,
    /// How many were still followed just before.
    pub at_risk: usize,
}

/// The Kaplan-Meier curve: a step at each time someone died.
pub fn kaplan_meier(people: &[Followed]) -> Vec<Step> {
    let mut alive = 1.0;
    deaths(people)
        .into_iter()
        .map(|time| {
            let at_risk = people.iter().filter(|p| p.0 >= time).count();
            let died = people.iter().filter(|p| p.1 && p.0 == time).count();
            alive *= 1.0 - died as f64 / at_risk as f64;
            Step {
                time,
                alive,
                at_risk,
            }
        })
        .collect()
}

/// When anyone died, in order.
fn deaths(people: &[Followed]) -> Vec<f64> {
    let mut t: Vec<f64> = people.iter().filter(|p| p.1).map(|p| p.0).collect();
    t.sort_by(f64::total_cmp);
    t.dedup();
    t
}

/// The log-rank test: how likely the curves of `groups` differ this much by
/// chance. `None` for fewer than two groups with people, or no deaths.
pub fn log_rank(groups: &[Vec<Followed>]) -> Option<f64> {
    let groups: Vec<&Vec<Followed>> = groups.iter().filter(|g| !g.is_empty()).collect();
    let k = groups.len().checked_sub(1).filter(|k| *k > 0)?;
    let all: Vec<Followed> = groups.iter().flat_map(|g| g.iter().copied()).collect();
    let mut off = vec![0.0; k];
    let mut var = vec![vec![0.0; k]; k];
    for t in deaths(&all) {
        let risk = |g: &[Followed]| g.iter().filter(|p| p.0 >= t).count() as f64;
        let died = |g: &[Followed]| g.iter().filter(|p| p.1 && p.0 == t).count() as f64;
        let (n, d) = (risk(&all), died(&all));
        let r: Vec<f64> = groups.iter().map(|g| risk(g)).collect();
        for i in 0..k {
            off[i] += died(groups[i]) - d * r[i] / n;
            if n > 1.0 {
                for j in 0..k {
                    let same = f64::from(u8::from(i == j));
                    var[i][j] += d * (n - d) / (n - 1.0) * r[i] / n * (same - r[j] / n);
                }
            }
        }
    }
    let x = solve(var, off.clone())?;
    let chi2: f64 = off.iter().zip(x).map(|(a, b)| a * b).sum();
    Some(chi2_above(chi2, k as f64))
}

/// Solve a small system by elimination.
fn solve(mut m: Vec<Vec<f64>>, mut v: Vec<f64>) -> Option<Vec<f64>> {
    let n = v.len();
    for i in 0..n {
        let p = (i..n).max_by(|a, b| m[*a][i].abs().total_cmp(&m[*b][i].abs()))?;
        m.swap(i, p);
        v.swap(i, p);
        if m[i][i].abs() < 1e-12 {
            return None;
        }
        for r in i + 1..n {
            let f = m[r][i] / m[i][i];
            for c in i..n {
                m[r][c] -= f * m[i][c];
            }
            v[r] -= f * v[i];
        }
    }
    for i in (0..n).rev() {
        let rest: f64 = (i + 1..n).map(|c| m[i][c] * v[c]).sum();
        v[i] = (v[i] - rest) / m[i][i];
    }
    Some(v)
}

/// A hazard ratio and its 95% confidence interval.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hazard {
    pub ratio: f64,
    pub low: f64,
    pub high: f64,
}

/// The hazard of `high` over that of `low`: Cox's model with one yes-or-no
/// variable, ties as Efron has them. `None` if someone died in only one of
/// the groups: the ratio has no estimate then.
pub fn hazard_ratio(high: &[Followed], low: &[Followed]) -> Option<Hazard> {
    if deaths(high).is_empty() || deaths(low).is_empty() {
        return None;
    }
    let all: Vec<Followed> = high.iter().chain(low).copied().collect();
    let times = deaths(&all);
    let count =
        |g: &[Followed], f: &dyn Fn(&Followed) -> bool| g.iter().filter(|p| f(p)).count() as f64;
    let mut b = 0.0f64;
    let mut info = 0.0;
    for _ in 0..100 {
        let (mut score, mut i) = (0.0, 0.0);
        let e = b.exp();
        for &t in &times {
            let (rh, rl) = (count(high, &|p| p.0 >= t), count(low, &|p| p.0 >= t));
            let dh = count(high, &|p| p.1 && p.0 == t);
            let dl = count(low, &|p| p.1 && p.0 == t);
            score += dh;
            let d = dh + dl;
            for l in 0..d as usize {
                let f = l as f64 / d;
                let h = e * (rh - f * dh);
                let share = h / (h + rl - f * dl);
                score -= share;
                i += share * (1.0 - share);
            }
        }
        info = i;
        let step = (score / i).clamp(-2.0, 2.0);
        b += step;
        if step.abs() < 1e-10 {
            break;
        }
    }
    let wide = 1.959_963_984_540_054 / info.sqrt();
    (b.is_finite() && wide.is_finite()).then(|| Hazard {
        ratio: b.exp(),
        low: (b - wide).exp(),
        high: (b + wide).exp(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: [Followed; 7] = [
        (5.0, true),
        (8.0, false),
        (12.0, true),
        (12.0, true),
        (20.0, false),
        (23.0, true),
        (30.0, false),
    ];
    const B: [Followed; 6] = [
        (3.0, true),
        (4.0, true),
        (5.0, true),
        (9.0, false),
        (12.0, true),
        (15.0, true),
    ];
    const C: [Followed; 3] = [(10.0, true), (40.0, false), (41.0, true)];

    fn near(a: f64, b: f64) {
        assert!((a / b - 1.0).abs() < 1e-6, "{a}, not {b}");
    }

    #[test]
    fn curves_step_at_each_death() {
        let k = kaplan_meier(&A);
        let alive: Vec<f64> = k.iter().map(|s| s.alive).collect();
        assert_eq!(k.iter().map(|s| s.at_risk).collect::<Vec<_>>(), [7, 5, 2]);
        for (a, b) in alive.iter().zip([6.0 / 7.0, 18.0 / 35.0, 9.0 / 35.0]) {
            near(*a, b);
        }
    }

    #[test]
    fn log_rank_and_hazard_as_lifelines() {
        near(
            log_rank(&[A.to_vec(), B.to_vec()]).unwrap(),
            0.062139961683738885,
        );
        let three = [A.to_vec(), B.to_vec(), C.to_vec()];
        near(log_rank(&three).unwrap(), 0.07676790481342817);
        let h = hazard_ratio(&B, &A).unwrap();
        near(h.ratio, 3.4245098238789597);
        near(h.low, 0.8050021660453093);
        near(h.high, 14.567995004852493);
    }

    #[test]
    fn nothing_to_compare() {
        assert_eq!(log_rank(&[A.to_vec(), Vec::new()]), None);
        assert_eq!(log_rank(&[vec![(1.0, false)], vec![(2.0, false)]]), None);
        assert_eq!(hazard_ratio(&A, &[(3.0, false)]), None);
    }
}
