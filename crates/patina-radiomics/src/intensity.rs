/// The middle of sorted `v`, as IBSI gives it: the mean of the two middle
/// values if there is no single one.
fn median(v: &[f64]) -> f64 {
    let n = v.len();
    0.5 * (v[(n - 1) / 2] + v[n / 2])
}

/// The value at or below which `share` of sorted `v` lies.
fn percentile(v: &[f64], share: f64) -> f64 {
    let rank = (share * v.len() as f64 - 1e-9).ceil() as usize;
    v[rank.clamp(1, v.len()) - 1]
}

fn mean(v: impl Iterator<Item = f64> + Clone) -> f64 {
    let n = v.clone().count();
    v.sum::<f64>() / n as f64
}

/// How many levels a filter's result is put in for its entropy: it has no
/// units a bin width could be given in.
const LEVELS: f64 = 64.0;

/// First-order features of `values`. Entropy and uniformity are of a
/// histogram of bins `bin` wide, or of 64 bins without it.
pub fn intensity(values: &[f64], bin: Option<f64>) -> Vec<(&'static str, f64)> {
    if values.is_empty() {
        return intensity(&[0.0], bin)
            .into_iter()
            .map(|(n, _)| (n, f64::NAN))
            .collect();
    }
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let n = v.len() as f64;
    let m = mean(v.iter().copied());
    let moment = |k: i32| v.iter().map(|x| (x - m).powi(k)).sum::<f64>() / n;
    let (var, third, fourth) = (moment(2), moment(3), moment(4));
    let std = var.sqrt();
    let mid = median(&v);
    let [p10, p25, p75, p90] = [0.1, 0.25, 0.75, 0.9].map(|p| percentile(&v, p));
    let (min, max) = (v[0], v[v.len() - 1]);
    let away = |from: f64, v: &[f64]| mean(v.iter().map(|x| (x - from).abs()));
    // The values between the 10th and 90th percentiles.
    let robust: Vec<f64> = v
        .iter()
        .copied()
        .filter(|x| (p10..=p90).contains(x))
        .collect();
    let energy: f64 = v.iter().map(|x| x * x).sum();
    let width = bin.unwrap_or((max - min) / LEVELS);
    let mut bins = std::collections::BTreeMap::<i64, f64>::new();
    for x in &v {
        // From 0 for a bin width, so that bins are the same for all.
        let from = if bin.is_some() { 0.0 } else { min };
        let k = if width > 0.0 {
            ((x - from) / width).floor() as i64
        } else {
            0
        };
        let k = if bin.is_none() {
            k.min(LEVELS as i64 - 1)
        } else {
            k
        };
        *bins.entry(k).or_default() += 1.0 / n;
    }
    vec![
        ("mean", m),
        ("variance", var),
        ("std", std),
        ("skewness", third / var.powf(1.5)),
        ("kurtosis", fourth / (var * var) - 3.0),
        ("median", mid),
        ("minimum", min),
        ("p10", p10),
        ("p90", p90),
        ("maximum", max),
        ("interquartile_range", p75 - p25),
        ("range", max - min),
        ("mean_absolute_deviation", away(m, &v)),
        (
            "robust_mean_absolute_deviation",
            away(mean(robust.iter().copied()), &robust),
        ),
        ("median_absolute_deviation", away(mid, &v)),
        (
            "robust_median_absolute_deviation",
            away(median(&robust), &robust),
        ),
        ("coefficient_of_variation", std / m),
        ("quartile_dispersion", (p75 - p25) / (p75 + p25)),
        ("energy", energy),
        ("root_mean_square", (energy / n).sqrt()),
        (
            "entropy",
            -bins.values().map(|p| p * p.log2()).sum::<f64>() + 0.0,
        ),
        ("uniformity", bins.values().map(|p| p * p).sum()),
    ]
}
