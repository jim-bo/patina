//! Where to keep a non-rigid field, and where not.
//!
//! The field is fitted at about 10 µm a pixel, so where the rigid result is
//! already good it adds a micron or two of error, and on neighbouring
//! sections it bends tissue to match things that are not the same. This
//! module compares the two results place by place at close to cell
//! resolution, and scales the field down to nothing where the bend does not
//! help. A slide with a torn-off part is bent in that part only.

use patina_types::DisplacementField;
use patina_types::Vec2;

use crate::validate::{SCALES, Shift, ValidateOptions};

/// Least correlation at which a place can speak for either result. Single
/// cells of the same section score above it nearly everywhere (0.5 to 0.95);
/// after bending HTAN SARDANA's neighbouring sections onto each other, 9 of
/// 10 places that seemed to gain stayed below 0.41.
const SURE: f64 = 0.45;

/// A place where one result is clearly better, and the shift each leaves
/// there, in microns.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vote {
    pub at: Vec2,
    pub rigid: f64,
    pub bent: f64,
}

/// Compare the two results at `places`, given what [`crate::validate::shifts`]
/// found there for each. Only matches of single cells count (at `finest` or
/// the next scale): the field was fitted to the larger detail. A place where
/// neither result is clearly better casts no vote.
pub fn votes(
    places: &[Vec2],
    rigid: &[Shift],
    bent: &[Shift],
    finest: f64,
    opts: &ValidateOptions,
) -> Vec<Vote> {
    // A result that matches nowhere near is at least this far off.
    let beyond = opts.search as f64 * SCALES[SCALES.len() - 1] * finest;
    let at = |found: &[Shift], p: &Vec2| found.iter().map(|s| s.check).find(|c| c.at == [p.x, p.y]);
    let clearly = |a: f64, b: f64| a <= (b * 0.8).min(b - 0.25 * finest);
    places
        .iter()
        .filter_map(|p| {
            let (r, b) = (at(rigid, p), at(bent, p));
            let sure = |c: &Option<crate::validate::Check>| {
                c.is_some_and(|c| c.resolution <= 2.01 * finest && c.score >= SURE)
            };
            let error = |c: &Option<crate::validate::Check>| c.map_or(beyond, |c| c.error);
            let vote = Vote {
                at: *p,
                rigid: error(&r),
                bent: error(&b),
            };
            let speaks = (sure(&b) && clearly(vote.bent, vote.rigid))
                || (sure(&r) && clearly(vote.rigid, vote.bent));
            speaks.then_some(vote)
        })
        .collect()
}

/// Whether a bend helps anywhere at all: in at least a tenth of the
/// `places` compared, and in no fewer than five.
pub fn helps(votes: &[Vote], places: usize) -> bool {
    let gained = votes.iter().filter(|v| v.bent < v.rigid).count();
    gained >= 5.max(places.div_ceil(10))
}

/// Scale `field` at each node by how much better the bend is around it, from
/// 0 (rigid is better) to 1. An error counts up to ten times `finest`, so a
/// part that is hopelessly off does not decide for the tissue far from it.
pub fn keep_where_better(field: &mut DisplacementField, votes: &[Vote], finest: f64) {
    if votes.is_empty() {
        return;
    }
    // The usual distance between votes.
    let side = |f: fn(&Vote) -> f64| {
        let (lo, hi) = votes.iter().fold((f64::MAX, f64::MIN), |(lo, hi), v| {
            (lo.min(f(v)), hi.max(f(v)))
        });
        hi - lo
    };
    let area = side(|v| v.at.x) * side(|v| v.at.y);
    let near2 = (area / votes.len() as f64).max(1.0);
    for row in 0..field.rows {
        for col in 0..field.cols {
            let x = field.origin[0] + col as f64 * field.spacing[0];
            let y = field.origin[1] + row as f64 * field.spacing[1];
            let (mut rigid, mut bent) = (0.0, 0.0);
            for v in votes {
                let d2 = (v.at.x - x).powi(2) + (v.at.y - y).powi(2);
                let w = 1.0 / (d2 + near2).powi(2);
                rigid += w * v.rigid.min(10.0 * finest);
                bent += w * v.bent.min(10.0 * finest);
            }
            // Nearly all or nothing: half a bend helps nobody.
            let (r, b) = (rigid.powi(4), bent.powi(4));
            let keep = (r / (r + b).max(f64::MIN_POSITIVE)) as f32;
            let i = row * field.cols + col;
            field.dx[i] *= keep;
            field.dy[i] *= keep;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::Check;

    fn found(places: &[Vec2], errors: &[f64], score: f64, resolution: f64) -> Vec<Shift> {
        places
            .iter()
            .zip(errors)
            .map(|(p, e)| Shift {
                check: Check {
                    at: [p.x, p.y],
                    error: *e,
                    score,
                    resolution,
                },
                by: Vec2::new(0.0, 0.0),
            })
            .collect()
    }

    fn grid() -> Vec<Vec2> {
        (0..100)
            .map(|i| Vec2::new(f64::from(i % 10) * 100.0, f64::from(i / 10) * 100.0))
            .collect()
    }

    /// A bend is kept only on clear evidence at the scale of single cells.
    #[test]
    fn a_bend_must_clearly_beat_the_rigid_result() {
        let places = grid();
        let o = ValidateOptions::default();
        let compare = |rigid: f64, bent: f64, score, resolution| {
            let r = found(&places, &[rigid; 100], 0.9, 2.0);
            let b = found(&places, &[bent; 100], score, resolution);
            helps(&votes(&places, &r, &b, 2.0, &o), places.len())
        };
        assert!(compare(20.0, 1.5, 0.9, 2.0));
        assert!(!compare(0.1, 1.5, 0.9, 2.0), "below a pixel counts too");
        assert!(!compare(2.0, 1.9, 0.9, 2.0), "too close to call");
        assert!(!compare(0.3, 0.1, 0.9, 2.0), "a gain nobody can use");
        assert!(!compare(20.0, 1.5, 0.3, 2.0), "a poor match");
        assert!(
            !compare(20.0, 1.5, 0.9, 8.0),
            "only larger structure matches"
        );
        // Rigid may match nowhere; the bend has to.
        let b = found(&places, &[1.5; 100], 0.9, 2.0);
        assert!(helps(&votes(&places, &[], &b, 2.0, &o), places.len()));
        assert!(!helps(&votes(&places, &b, &[], 2.0, &o), places.len()));
    }

    /// A slide torn down the middle: the field stays where the part moved.
    #[test]
    fn a_torn_slide_is_bent_on_one_side_only() {
        let votes: Vec<Vote> = grid()
            .into_iter()
            .map(|at| {
                let torn = at.x > 450.0;
                Vote {
                    at,
                    rigid: if torn { 500.0 } else { 0.1 },
                    bent: 1.5,
                }
            })
            .collect();
        let mut field = DisplacementField::zeros(10, 10, [0.0, 0.0], [100.0, 100.0]);
        field.dx.fill(1.0);
        field.dy.fill(1.0);
        keep_where_better(&mut field, &votes, 2.0);
        for row in 0..10 {
            assert!(
                field.dx[row * 10] < 0.5,
                "{:?}",
                &field.dx[row * 10..][..10]
            );
            assert!(field.dx[row * 10 + 9] > 0.99);
        }
    }
}
