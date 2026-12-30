//! A second, finer rigid fit.
//!
//! The first fit matches features on images of about 1,000 pixels, some
//! 20 µm to a pixel on a whole slide, so it is easily half a pixel (10 µm)
//! off even where a perfect answer exists. This step measures how far off it
//! is at many places at close to cell resolution, and fits the same kind of
//! transform again to what it finds. VALIS's micro-registration looks at the
//! same kind of patches, but to bend the image; nothing is bent here.
//!
//! The places are never those the result is checked at (see [`places`]), so
//! the check stays independent.

use patina_types::transform::{Affine, apply, invert};
use patina_types::{PatinaError, TileSource, Transform, Vec2};

use crate::fit::{self, Model};
use crate::preprocess::Modality;
use crate::validate::{Inside, ValidateOptions, shifts};

/// Places measured for the second fit.
const PLACES: usize = 80;

/// Fewer matched places than this do not outweigh the first fit.
const MIN_MATCHED: usize = PLACES / 4;

/// Where to measure for the fit: up to [`PLACES`] of `candidates`, spread
/// out, whose compared area does not reach that of a `checked` place at the
/// finest scale. Empty when too few are left.
pub fn places(candidates: &[Vec2], checked: &[Vec2], reach: f64) -> Vec<Vec2> {
    let free: Vec<(Vec2, Vec2)> = candidates
        .iter()
        .filter(|p| apart(p, checked, reach))
        .map(|p| (*p, *p))
        .collect();
    let chosen: Vec<Vec2> = crate::spread(&free, PLACES)
        .iter()
        .map(|p| Vec2::new(p.fixed[0], p.fixed[1]))
        .collect();
    if chosen.len() < MIN_MATCHED {
        return Vec::new();
    }
    chosen
}

/// Up to `total - checked.len()` further places to check, spread out among
/// the `checked` ones and as far from those the fit used as [`places`] keeps
/// them.
pub fn more_checks(
    candidates: &[Vec2],
    checked: &[Vec2],
    fitted: &[Vec2],
    reach: f64,
    total: usize,
) -> Vec<Vec2> {
    let free: Vec<Vec2> = candidates
        .iter()
        .filter(|p| apart(p, fitted, reach))
        .copied()
        .collect();
    crate::farthest(&free, checked, total.saturating_sub(checked.len()))
        .into_iter()
        .map(|i| free[i])
        .collect()
}

/// Whether what is compared at `p` shares nothing with that at any of `others`.
fn apart(p: &Vec2, others: &[Vec2], reach: f64) -> bool {
    others
        .iter()
        .all(|c| (p.x - c.x).abs() >= reach || (p.y - c.y).abs() >= reach)
}

/// Fit `model` again, starting from `first` (moving → fixed, level-0
/// pixels), to the shifts measured at `places`. `None` when too few match.
#[allow(clippy::too_many_arguments)]
pub fn refine(
    fixed: &dyn TileSource,
    moving: &dyn TileSource,
    first: &Affine,
    model: Model,
    inside: &Inside,
    places: &[Vec2],
    modalities: (Modality, Modality),
    opts: &ValidateOptions,
) -> Result<Option<Affine>, PatinaError> {
    let mut now = *first;
    // Once more from the better start: more places match, and at finer
    // scales.
    for _ in 0..2 {
        let Some(back) = invert(&now) else {
            return Ok(None);
        };
        let t = Transform::affine(now);
        let found = shifts(fixed, moving, &t, inside, places, modalities, opts)?;
        if found.len() < MIN_MATCHED {
            return Ok(None);
        }
        let dst: Vec<Vec2> = found
            .iter()
            .map(|s| Vec2::new(s.check.at[0], s.check.at[1]))
            .collect();
        let src: Vec<Vec2> = found
            .iter()
            .zip(&dst)
            .map(|(s, d)| apply(&back, Vec2::new(d.x + s.by.x, d.y + s.by.y)))
            .collect();
        // A patch pixel, in fixed level-0 pixels.
        let px = fixed
            .info()
            .microns_per_pixel
            .filter(|u| *u > 0.0 && moving.info().microns_per_pixel.is_some_and(|m| m > 0.0))
            .unwrap_or(1.0);
        let noise: Vec<f64> = found.iter().map(|s| s.check.resolution / px).collect();
        match fit::fit_robust(model, &src, &dst, &noise) {
            Some(m) => now = m,
            None => return Ok(None),
        }
    }
    Ok(Some(now))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No place the fit uses shares tissue with one the check uses.
    #[test]
    fn fit_places_keep_away_from_checked_ones() {
        let grid: Vec<Vec2> = (0..400)
            .map(|i| Vec2::new(f64::from(i % 20) * 50.0, f64::from(i / 20) * 50.0))
            .collect();
        let checked = [Vec2::new(200.0, 200.0), Vec2::new(700.0, 500.0)];
        let chosen = places(&grid, &checked, 120.0);
        assert_eq!(chosen.len(), PLACES);
        for p in &chosen {
            for c in &checked {
                assert!((p.x - c.x).abs() >= 120.0 || (p.y - c.y).abs() >= 120.0);
            }
        }
        // Nor does one added to state the error.
        let more = more_checks(&grid, &checked, &chosen, 60.0, 12);
        assert_eq!(more.len(), 10);
        assert!(more.iter().all(|p| apart(p, &chosen, 60.0)));
        assert!(more.iter().all(|p| !checked.contains(p)));
        // Nowhere left to measure: no second fit, rather than a shared place.
        assert!(places(&grid, &checked, 2000.0).is_empty());
    }
}
