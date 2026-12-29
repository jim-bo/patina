//! One scale for the scores of several networks. Each network is sure of
//! itself in its own way, so the same score means different things from two
//! of them. A line through the log-odds, fitted on the patients a network
//! has not seen, makes its scores mean what they say (Platt 1999). It keeps
//! their order.

use crate::model::logistic;

/// The line may be flat, but must not turn the order around.
const LEAST: f64 = 1e-3;

/// What a network's log-odds are multiplied by, and what is added.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    by: f64,
    add: f64,
}

/// The log-odds of a score. A score of just 0 or 1 is taken to be a little
/// inside.
fn odds(score: f64) -> f64 {
    let p = score.clamp(1e-15, 1.0 - 1e-15);
    (p / (1.0 - p)).ln()
}

impl Scale {
    /// Fit it on scores of patients whose outcome is known.
    pub fn of(scores: &[(f64, bool)]) -> Scale {
        let positive = scores.iter().filter(|s| s.1).count() as f64;
        let negative = scores.len() as f64 - positive;
        // Platt's targets, a little inside 0 and 1: a network that makes no
        // mistake on a few patients is still not certain.
        let (high, low) = ((positive + 1.0) / (positive + 2.0), 1.0 / (negative + 2.0));
        let points: Vec<(f64, f64)> = scores
            .iter()
            .map(|(p, y)| (odds(*p), if *y { high } else { low }))
            .collect();
        let loss = |by: f64, add: f64| -> f64 {
            let one = |(x, t): &(f64, f64)| {
                let z = by * x + add;
                // log(1 + exp(z)), without overflow.
                z.max(0.0) + (-z.abs()).exp().ln_1p() - t * z
            };
            points.iter().map(one).sum()
        };
        let climb = |mut by: f64, mut add: f64, turn: bool| {
            for _ in 0..200 {
                let (mut g, mut h) = ([0.0; 2], [1e-9, 0.0, 1e-9]);
                for (x, t) in &points {
                    let p = logistic(by * x + add);
                    let w = p * (1.0 - p);
                    g[0] += (p - t) * x;
                    g[1] += p - t;
                    h[0] += w * x * x;
                    h[1] += w * x;
                    h[2] += w;
                }
                let step = if turn {
                    let d = h[0] * h[2] - h[1] * h[1];
                    [
                        (h[2] * g[0] - h[1] * g[1]) / d,
                        (h[0] * g[1] - h[1] * g[0]) / d,
                    ]
                } else {
                    [0.0, g[1] / h[2]]
                };
                let (now, mut size) = (loss(by, add), 1.0);
                while size > 1e-9 && loss(by - size * step[0], add - size * step[1]) > now {
                    size /= 2.0;
                }
                if size <= 1e-9 || !step.iter().all(|s| s.is_finite()) {
                    break;
                }
                by -= size * step[0];
                add -= size * step[1];
                if step.iter().all(|s| (size * s).abs() < 1e-10) {
                    break;
                }
            }
            (by, add)
        };
        let (mut by, mut add) = climb(0.0, 0.0, true);
        if by < LEAST {
            by = LEAST;
            add = climb(by, 0.0, false).1;
        }
        Scale { by, add }
    }

    /// The log-odds of `score` on the common scale.
    pub fn odds(self, score: f64) -> f64 {
        self.by * odds(score) + self.add
    }

    pub fn score(self, score: f64) -> f64 {
        logistic(self.odds(score))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_agrees_with_scipy() {
        // The same loss, minimised by scipy.optimize (BFGS, gtol 1e-10).
        let p = [0.001, 0.02, 0.0004, 0.3, 0.9, 0.05, 0.999, 0.6];
        let y = [false, false, false, false, true, true, true, false];
        let of = Scale::of(&p.into_iter().zip(y).collect::<Vec<_>>());
        assert!((of.by - 0.2058528).abs() < 1e-5, "{of:?}");
        assert!((of.add + 0.1887378).abs() < 1e-5, "{of:?}");
    }

    #[test]
    fn the_order_is_kept_even_where_a_network_is_wrong() {
        let wrong = [(0.9, false), (0.8, false), (0.1, true), (0.2, true)];
        let of = Scale::of(&wrong);
        assert!(of.score(0.9) > of.score(0.1));
        assert!((of.score(0.5) - 0.5).abs() < 0.01);
        for sure in [0.0, 1.0] {
            assert!(of.score(sure).is_finite());
        }
    }
}
