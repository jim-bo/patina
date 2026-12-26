//! How far apart two patients are on a network of features: the least work
//! to turn one's values into the other's.
//!
//! This is the unbalanced optimal transport of Oh et al. 2025
//! (doi:10.1016/j.csbj.2025.10.066). A feature's value is an amount. Moving
//! one unit to a linked feature costs 1 for each link on the way; adding or
//! taking away a unit costs 1.
//!
//! At that price no unit travels further than one link: taking it away here
//! and adding it there costs 2. So the least work is the sum of all
//! differences, less 1 for each unit that can move from a feature with too
//! much to a linked one with too little. The most that can is a maximum flow,
//! which needs no linear programme.

/// Which features of a part are linked, for each of them.
pub type Links = Vec<Vec<usize>>;

/// The least work between `a` and `b`, each a value for every feature of a
/// network. Values must not be negative.
pub fn distance(a: &[f64], b: &[f64], links: &Links) -> f64 {
    let total: f64 = a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum();
    total - movable(a, b, links)
}

/// The most that can move along single links from where `a` has more to where
/// it has less: maximum flow by shortest ways (Edmonds and Karp).
fn movable(a: &[f64], b: &[f64], links: &Links) -> f64 {
    let n = a.len();
    let mut over: Vec<f64> = a.iter().zip(b).map(|(x, y)| (x - y).max(0.0)).collect();
    let mut under: Vec<f64> = a.iter().zip(b).map(|(x, y)| (y - x).max(0.0)).collect();
    // What moves from i to its k-th neighbour, to be taken back if need be.
    let mut moved: Vec<Vec<f64>> = links.iter().map(|l| vec![0.0; l.len()]).collect();
    let small = 1e-12 * a.iter().chain(b).fold(0.0f64, |m, v| m.max(v.abs()));
    let mut sum = 0.0;
    loop {
        // Search from every feature with some left over. A step goes to a
        // neighbour with too little, or back along what was moved to one.
        #[derive(Clone, Copy)]
        enum From {
            Nowhere,
            Start,
            Along(usize, usize),
            Back(usize),
        }
        let mut givers = vec![From::Nowhere; n];
        let mut takers = vec![From::Nowhere; n];
        let mut queue = std::collections::VecDeque::new();
        for i in 0..n {
            if over[i] > small {
                givers[i] = From::Start;
                queue.push_back((true, i));
            }
        }
        let mut end = None;
        while let Some((giver, i)) = queue.pop_front() {
            if giver {
                for (k, &j) in links[i].iter().enumerate() {
                    if matches!(takers[j], From::Nowhere) && b[j] > a[j] {
                        takers[j] = From::Along(i, k);
                        queue.push_back((false, j));
                    }
                }
            } else if under[i] > small {
                end = Some(i);
                break;
            } else {
                for &g in &links[i] {
                    if matches!(givers[g], From::Nowhere)
                        && let Some(k) = links[g].iter().position(|j| *j == i)
                        && moved[g][k] > small
                    {
                        givers[g] = From::Back(k);
                        queue.push_back((true, g));
                    }
                }
            }
        }
        let Some(end) = end else { break };
        // Walk back, first for how much can go this way, then to move it.
        let mut path = Vec::new();
        let mut at = end;
        let mut most = under[end];
        let start = loop {
            let From::Along(g, k) = takers[at] else {
                unreachable!("a taker is reached from a giver")
            };
            path.push((g, k, 1.0));
            match givers[g] {
                From::Back(k) => {
                    most = most.min(moved[g][k]);
                    path.push((g, k, -1.0));
                    at = links[g][k];
                }
                _ => break g,
            }
        };
        most = most.min(over[start]);
        for (g, k, sign) in path {
            moved[g][k] += sign * most;
        }
        over[start] -= most;
        under[end] -= most;
        sum += most;
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_moves_one_link_and_no_further() {
        // A line of four.
        let line: Links = vec![vec![1], vec![0, 2], vec![1, 3], vec![2]];
        let d = |a: [f64; 4], b: [f64; 4]| distance(&a, &b, &line);
        assert_eq!(d([1., 0., 0., 0.], [1., 0., 0., 0.]), 0.0);
        assert_eq!(d([1., 0., 0., 0.], [0., 1., 0., 0.]), 1.0);
        assert_eq!(d([1., 0., 0., 0.], [0., 0., 1., 0.]), 2.0);
        assert_eq!(d([1., 0., 0., 0.], [0., 0., 0., 1.]), 2.0);
        assert_eq!(d([3., 0., 0., 0.], [0., 1., 0., 0.]), 3.0);
        // Greedy pairing would send 1's surplus to 0 or leave 3 waiting.
        assert_eq!(d([0., 1., 0., 1.], [1., 0., 1., 0.]), 2.0);
    }

    #[test]
    fn as_the_linear_programme() {
        for (a, b, links, want) in LP {
            let links: Links = links.iter().map(|l| l.to_vec()).collect();
            let got = distance(a, b, &links);
            assert!((got - want).abs() < 1e-6, "{got}, not {want}");
        }
    }

    type Case = (
        &'static [f64],
        &'static [f64],
        &'static [&'static [usize]],
        f64,
    );

    /// Random networks solved as the paper's linear programme by SciPy's
    /// `linprog`.
    #[rustfmt::skip]
    #[allow(clippy::approx_constant)] // a random 3.14
    const LP: &[Case] = &[
        (&[0.92, 7.24, 2.93, 5.41, 9.24], &[2.76, 7.25, 1.6, 3.22, 9.69], &[&[2, 4], &[2, 4], &[0, 1, 4], &[4], &[0, 1, 2, 3]], 4.04),
        (&[4.07, 2.83, 1.76, 3.14, 7.14, 3.13, 9.18], &[5.76, 1.37, 9.71, 8.81, 7.74, 1.57, 7.91], &[&[2, 4, 6], &[5], &[0, 3], &[2], &[0, 5], &[1, 4], &[0]], 18.33),
        (&[5.56, 0.33, 9.24, 1.86, 3.5, 6.74, 4.61, 5.7, 5.89], &[1.58, 0.13, 9.52, 8.09, 1.54, 6.7, 5.1, 7.37, 1.44], &[&[5, 7, 8], &[5], &[3, 5], &[2, 6], &[5], &[0, 1, 2, 4], &[3], &[0], &[0]], 17.59),
        (&[1.21, 6.32, 9.53, 3.81, 4.51, 6.75, 9.33, 2.03, 1.55, 3.53, 9.57, 5.43], &[0.66, 4.27, 9.73, 1.22, 2.32, 9.65, 0.51, 6.91, 5.33, 8.33, 9.15, 3.57], &[&[2, 3, 4], &[2, 3, 5, 10], &[0, 1, 5, 7, 8], &[0, 1, 4, 5, 9], &[0, 3, 5, 6, 8, 11], &[1, 2, 3, 4, 6, 7], &[4, 5], &[2, 5, 9, 10], &[2, 4], &[3, 7], &[1, 7], &[4]], 26.74),
    ];
}
