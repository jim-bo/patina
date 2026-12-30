//! A cut-off set with known patients of the place where it is used.
//!
//! Their scores and a new patient's are alike, so a new positive patient is
//! as likely to come at any place in their order. With `n` known ones, a
//! cut-off at the `k`th highest score finds a new one with a chance of at
//! least `k / (n + 1)`. That is one patient stricter than the share of the
//! known ones, which would promise too much when they are few.

use std::collections::BTreeSet;

use patina_stats::{Rng, seed_of};

use crate::run::Score;

/// The place, from the top, of the known patient who sets the cut-off.
fn place(known: usize, share: f64) -> Option<usize> {
    let k = (share * (known + 1) as f64 - 1e-9).ceil().max(1.0) as usize;
    (k <= known).then_some(k)
}

/// The fewest known patients for whom a cut-off can find `share` of new ones.
pub fn fewest(share: f64) -> Option<usize> {
    (1..=10_000).find(|n| place(*n, share).is_some())
}

/// The cut-off that `known` positive patients' scores set.
pub fn cut_off(known: impl IntoIterator<Item = f64>, share: f64) -> Option<f64> {
    let mut known: Vec<f64> = known.into_iter().collect();
    known.sort_by(|a, b| b.total_cmp(a));
    known.get(place(known.len(), share)? - 1).copied()
}

/// Which `n` of `names` are taken as known. The same seed takes the same.
pub fn draw<'a>(names: &[&'a str], n: usize, seed: u64) -> Result<BTreeSet<&'a str>, String> {
    if n >= names.len() {
        return Err(format!(
            "local: {n} known positive patients leave none to test, of {} in the test set",
            names.len()
        ));
    }
    let mut order = names.to_vec();
    order.sort_unstable();
    Rng::new(seed_of(&format!("known/{seed}"))).shuffle(&mut order);
    Ok(order.into_iter().take(n).collect())
}

/// What a cut-off gives, or how far that moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shares {
    pub sensitivity: f64,
    pub specificity: f64,
}

/// What other draws of `n` known patients would have given: the middle and
/// the range that 95% of them fall in.
pub fn other_draws(all: &[Score], n: usize, share: f64) -> Option<[Shares; 3]> {
    const DRAWS: usize = 1000;
    let of = |positive: bool| {
        let mine = all.iter().filter(move |s| s.positive == positive);
        mine.map(|s| s.attention).collect::<Vec<f64>>()
    };
    let (mut positive, negative) = (of(true), of(false));
    if n >= positive.len() || negative.is_empty() {
        return None;
    }
    let mut rng = Rng::new(seed_of("other draws"));
    let (mut found, mut spared) = (Vec::new(), Vec::new());
    for _ in 0..DRAWS {
        rng.shuffle(&mut positive);
        let (known, new) = positive.split_at(n);
        let cut = cut_off(known.iter().copied(), share)?;
        let part = |of: &[f64], high: bool| {
            of.iter().filter(|s| (**s >= cut) == high).count() as f64 / of.len() as f64
        };
        found.push(part(new, true));
        spared.push(part(&negative, false));
    }
    found.sort_by(f64::total_cmp);
    spared.sort_by(f64::total_cmp);
    Some([0.5, 0.025, 0.975].map(|q| {
        let i = (q * (DRAWS - 1) as f64).round() as usize;
        Shares {
            sensitivity: found[i],
            specificity: spared[i],
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::share;

    #[test]
    fn it_takes_nine_known_patients_to_find_nine_in_ten() {
        assert_eq!(fewest(0.9), Some(9));
        assert_eq!(fewest(0.95), Some(19));
        assert_eq!(fewest(0.5), Some(1));
        assert_eq!(fewest(1.0), None);
        let known = |n: usize| (1..=n).map(|i| i as f64);
        assert_eq!(cut_off(known(8), 0.9), None);
        assert_eq!(cut_off(known(9), 0.9), Some(1.0));
        assert_eq!(cut_off(known(19), 0.9), Some(2.0));
    }

    #[test]
    fn it_keeps_its_promise_on_new_patients() {
        for (n, least) in [(9, 0.9), (15, 0.9), (30, 0.9), (10, 0.8)] {
            let (mut rng, mut found) = (Rng::new(n as u64), 0.0);
            let draws = 20_000;
            for _ in 0..draws {
                let cut = cut_off((0..n).map(|_| share(&mut rng)), least).unwrap();
                found += 1.0 - cut;
            }
            let found = found / f64::from(draws);
            assert!(
                found > least - 0.003 && found < least + 0.05,
                "{n}: {found}"
            );
        }
    }

    #[test]
    fn the_same_seed_takes_the_same_patients() {
        let a = ["a", "b", "c", "d", "e", "f"];
        let b = ["f", "e", "d", "c", "b", "a"];
        assert_eq!(draw(&a, 3, 1), draw(&b, 3, 1));
        assert_eq!(draw(&a, 3, 1).unwrap().len(), 3);
        assert!((2..9).any(|seed| draw(&a, 3, seed) != draw(&a, 3, 1)));
        assert!(draw(&a, 6, 1).unwrap_err().contains("leave none"));
    }
}
