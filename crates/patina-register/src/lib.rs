//! Slide registration for Patina, in pure Rust.
//!
//! * [`fit_landmarks`]: a transform from matching points clicked on two
//!   slides, with the residual of each pair in microns.
//! * [`register`]: automatic alignment of two slides following VALIS's
//!   method (Gatenbee et al. 2023; see `NOTICE-VALIS.md`): process both
//!   slides into comparable single-channel images, normalise their
//!   intensities, match features and fit a similarity (or rigid, or
//!   affine) transform with RANSAC, fit it again at close to cell
//!   resolution ([`refine`]), then optionally compute a smooth dense
//!   displacement field for non-rigid alignment. The result is then checked
//!   on tissue patches the fit did not choose ([`validate`]); only a result
//!   that passes carries an error.
//!
//! All transforms map level-0 pixels of the **moving** slide onto level-0
//! pixels of the **fixed** slide (see [`patina_types::Transform`]).

pub mod bend;
pub mod coarse;
pub mod features;
pub mod fit;
pub mod gray;
pub mod nonrigid;
pub mod picture;
pub mod preprocess;
pub mod refine;
pub mod validate;
mod watch;

use std::time::Instant;

pub use patina_types::PointPair;
use patina_types::Progress;
use patina_types::RegistrationStatus;
use patina_types::transform::{Affine, apply, compose, invert};
use patina_types::{DisplacementField, PatinaError, TileSource, Transform, Vec2};
use serde::{Deserialize, Serialize};

pub use fit::Model;
pub use gray::Gray;
pub use preprocess::{Modality, Prepared};
use watch::{Watched, go_on};

/// What [`register`] computes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Rigid,
    /// VALIS's default rigid step.
    #[default]
    Similarity,
    Affine,
    /// Similarity, then a non-rigid displacement field.
    NonRigid,
}

impl Method {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "rigid" => Self::Rigid,
            "similarity" => Self::Similarity,
            "affine" => Self::Affine,
            "non_rigid" | "non-rigid" | "nonrigid" => Self::NonRigid,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Rigid => "rigid",
            Self::Similarity => "similarity",
            Self::Affine => "affine",
            Self::NonRigid => "non_rigid",
        }
    }

    fn model(self) -> Model {
        match self {
            Self::Rigid => Model::Rigid,
            Self::Affine => Model::Affine,
            Self::Similarity | Self::NonRigid => Model::Similarity,
        }
    }
}

/// Settings for [`register`].
#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub method: Method,
    /// Longest side of the images used for feature matching (VALIS:
    /// `max_image_dim_px`, 1024).
    pub rigid_dim: usize,
    /// Longest side of the images used for the non-rigid field (VALIS:
    /// `max_non_rigid_registration_dim_px`, 2048).
    pub non_rigid_dim: usize,
    /// RANSAC inlier threshold, in processed pixels.
    pub ransac_px: f64,
    pub seed: u64,
    /// Modalities, when the caller knows better than the channel names.
    pub fixed_modality: Option<Modality>,
    pub moving_modality: Option<Modality>,
    pub flow: nonrigid::FlowOptions,
    /// Bend a rough guess: run the non-rigid step even when the slides
    /// could not be matched. Off by default, because the field can bend
    /// tissue into a convincing wrong answer.
    pub continue_anyway: bool,
    /// Fit the rigid step a second time at close to cell resolution
    /// ([`refine`]).
    pub refine: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            method: Method::default(),
            rigid_dim: 1024,
            non_rigid_dim: 2048,
            ransac_px: 4.0,
            seed: 20261212,
            fixed_modality: None,
            moving_modality: None,
            flow: nonrigid::FlowOptions::default(),
            continue_anyway: false,
            refine: true,
        }
    }
}

/// The outcome of [`register`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Registration {
    pub method: Method,
    pub transform: Transform,
    /// Feature matches found, and how many RANSAC kept.
    pub matches: usize,
    pub inliers: usize,
    /// Whether the result was checked, and held up.
    pub status: RegistrationStatus,
    /// Median distance between the matched features the fit kept, after the
    /// rigid step and after the whole registration (VALIS's rTRE), in
    /// `error_unit`. `None` when there are none. The fit chose these
    /// features because they agree, so this is a fit residual, not an
    /// error, and bounds nothing.
    pub rigid_residual: Option<f64>,
    pub fit_residual: Option<f64>,
    /// The error that half (and 90%) of the tissue is within, as an upper
    /// limit held with 95% confidence ([`validate::Outcome::limit`]). `None`
    /// unless `status` is verified, or when too few places could be matched
    /// to know.
    pub error: Option<f64>,
    pub error_p90: Option<f64>,
    /// The same limit on half the tissue for the rigid step, when a warp was fitted on top of
    /// it: the warp itself cannot be checked this way.
    pub error_before_warp: Option<f64>,
    /// Every place checked, on the rigid step when `error_before_warp`.
    pub check: validate::Outcome,
    /// The finest error the check could measure (in `error_unit`).
    pub resolution: f64,
    pub error_unit: String,
    /// Correlation of the processed fixed and aligned moving images inside
    /// the tissue, before and after alignment (1 is a perfect match).
    pub correlation_before: f64,
    pub correlation_after: f64,
    /// Up to 60 inlier matches, spread over the tissue, in level-0 pixels:
    /// a starting set of landmarks the user can check and edit.
    pub landmarks: Vec<PointPair>,
    pub seconds: f64,
    pub notes: Vec<String>,
}

/// Fit a transform to landmark pairs. Returns the transform and each
/// pair's residual in fixed-slide pixels.
pub fn fit_landmarks(pairs: &[PointPair], model: Model) -> Result<(Affine, Vec<f64>), String> {
    if pairs.len() < model.min_points() {
        return Err(format!(
            "a {} fit needs at least {} landmark pairs (have {})",
            model.name(),
            model.min_points(),
            pairs.len()
        ));
    }
    let src: Vec<Vec2> = pairs
        .iter()
        .map(|p| Vec2::new(p.moving[0], p.moving[1]))
        .collect();
    let dst: Vec<Vec2> = pairs
        .iter()
        .map(|p| Vec2::new(p.fixed[0], p.fixed[1]))
        .collect();
    let m = fit::fit(model, &src, &dst).ok_or("the landmarks are degenerate (all in a line?)")?;
    let r = fit::residuals(&m, &src, &dst);
    Ok((m, r))
}

/// Level-0 coordinate of processed pixel centre `p` at `downsample`.
fn scale_affine(ds: f64) -> Affine {
    [ds, 0.0, 0.5 * ds, 0.0, ds, 0.5 * ds]
}

/// The level-0 position of processed pixel centre `p`.
fn lift(p: Vec2, ds: f64) -> Vec2 {
    Vec2::new((p.x + 0.5) * ds, (p.y + 0.5) * ds)
}

/// Downsamples (level-0 pixels per processed pixel) for both slides so the
/// longer of the two fits `dim` and, when both have pixel sizes, processed
/// pixels are the same size in microns.
fn downsamples(fixed: &dyn TileSource, moving: &dyn TileSource, dim: usize) -> (f64, f64) {
    let (fi, mi) = (fixed.info(), moving.info());
    let long = |i: &patina_types::SlideInfo| i.width().max(i.height()) as f64;
    match (fi.microns_per_pixel, mi.microns_per_pixel) {
        (Some(fu), Some(mu)) if fu > 0.0 && mu > 0.0 => {
            let um = (long(fi) * fu).max(long(mi) * mu) / dim as f64;
            ((um / fu).max(1.0), (um / mu).max(1.0))
        }
        _ => {
            let d = long(fi).max(long(mi)) / dim as f64;
            (d.max(1.0), d.max(1.0))
        }
    }
}

/// Prepare both slides at `dim` and normalise them to shared statistics.
fn prepare_pair(
    fixed: &dyn TileSource,
    moving: &dyn TileSource,
    dim: usize,
    opts: &Options,
) -> Result<(Prepared, Prepared), PatinaError> {
    let (dsf, dsm) = downsamples(fixed, moving, dim);
    let fm = opts
        .fixed_modality
        .unwrap_or_else(|| preprocess::modality(fixed));
    let mm = opts
        .moving_modality
        .unwrap_or_else(|| preprocess::modality(moving));
    let mut f = preprocess::prepare(fixed, dsf, fm)?;
    let mut m = preprocess::prepare(moving, dsm, mm)?;
    let target = preprocess::img_stats(&[(&f.image, &f.mask), (&m.image, &m.mask)]);
    f.image = preprocess::norm_img_stats(&f.image, &f.mask, &target);
    m.image = preprocess::norm_img_stats(&m.image, &m.mask, &target);
    Ok((f, m))
}

/// Where a pair is checked, and how.
struct Checkable {
    vopts: validate::ValidateOptions,
    inside: validate::Inside,
    /// Every place that could be compared.
    candidates: Vec<Vec2>,
    /// Those that are: up to [`CHECK_PLACES`], spread out.
    points: Vec<Vec2>,
}

impl Checkable {
    /// Every fixed-slide feature `kf` of `f` counts, not only the matches a
    /// fit kept: those are by definition where the fit is good (N31).
    fn new(
        fixed: &dyn TileSource,
        moving: &dyn TileSource,
        f: &Prepared,
        kf: &[features::Keypoint],
    ) -> Self {
        let um = match (
            fixed.info().microns_per_pixel,
            moving.info().microns_per_pixel,
        ) {
            (Some(u), Some(_)) if u > 0.0 => u,
            _ => 1.0,
        };
        let vopts = validate::ValidateOptions {
            um_per_px: (um * f.downsample / 12.0).max(0.25),
            ..Default::default()
        };
        // Not at the very edge of the tissue, where only its outline could
        // match.
        let inside = validate::Inside::new(f);
        let candidates: Vec<Vec2> = kf
            .iter()
            .map(|k| lift(k.pos, f.downsample))
            .filter(|p| validate::can_check(fixed, moving, &inside, *p, &vopts))
            .collect();
        let pairs: Vec<(Vec2, Vec2)> = candidates.iter().map(|p| (*p, *p)).collect();
        let points = spread(&pairs, CHECK_PLACES)
            .iter()
            .map(|p| Vec2::new(p.fixed[0], p.fixed[1]))
            .collect();
        Self {
            vopts,
            inside,
            candidates,
            points,
        }
    }
}

/// Automatically register `moving` onto `fixed`.
pub fn register(
    fixed: &dyn TileSource,
    moving: &dyn TileSource,
    opts: &Options,
) -> Result<Registration, PatinaError> {
    register_with(fixed, moving, opts, &Progress::new())
}

/// [`register`], saying in `progress` which step it is at. Cancelling
/// `progress` ends it soon after with an error.
pub fn register_with(
    fixed: &dyn TileSource,
    moving: &dyn TileSource,
    opts: &Options,
    progress: &Progress,
) -> Result<Registration, PatinaError> {
    let (fixed, moving) = (
        &Watched {
            source: fixed,
            progress,
        },
        &Watched {
            source: moving,
            progress,
        },
    );
    progress.set_total(if opts.method == Method::NonRigid {
        8
    } else {
        5
    });
    let begin = |step: usize, what: &str| {
        progress.set_done(step);
        progress.set_message(what);
        go_on(progress)
    };
    let t0 = Instant::now();
    let mut notes = Vec::new();
    begin(0, "reading the slides")?;
    let (f, m) = prepare_pair(fixed, moving, opts.rigid_dim, opts)?;

    // Rigid step: features, matches, RANSAC.
    begin(1, "matching the tissue")?;
    let det = features::DetectOptions::default();
    let kf = features::detect(&f.image, Some(&f.mask), det);
    let km = features::detect(&m.image, Some(&m.mask), det);
    let pairs = features::match_keypoints(&km, &kf, 0.9);
    let src: Vec<Vec2> = pairs.iter().map(|(i, _)| km[*i].pos).collect();
    let dst: Vec<Vec2> = pairs.iter().map(|(_, j)| kf[*j].pos).collect();
    let model = opts.method.model();
    let fitted = fit::ransac(model, &src, &dst, opts.ransac_px, 4000, opts.seed);
    let best_raw_inliers = fitted
        .as_ref()
        .map_or(0, |(_, inl)| inl.iter().filter(|f| **f).count());
    let mut used_coarse_match = false;
    let (a_proc, inliers, coarse_cands, mut pairs_count, mut fallback_inlier_pairs) = match fitted {
        Some((a, inl)) if best_raw_inliers >= 8 => (a, inl, Vec::new(), pairs.len(), Vec::new()),
        _ => {
            let cands = coarse::search(&f, &m);
            // Retry feature matching on CLAHE-equalised images with fixed
            // orientation once each coarse candidate removes the global
            // rotation: cross-stain contrast differences often scramble the
            // per-keypoint intensity-centroid angle even when architecture
            // matches cleanly.
            struct Recovered {
                affine: Affine,
                inliers: Vec<(Vec2, Vec2)>,
                matches: usize,
            }
            let mut recovered: Option<Recovered> = None;
            if !cands.is_empty() {
                let f_eq = preprocess::clahe(&f.image, 8, 0.01);
                let det_upright = features::DetectOptions {
                    oriented: false,
                    ..det
                };
                let kf_eq = features::detect(&f_eq, Some(&f.mask), det_upright);
                for cand in &cands {
                    let Some(inv_c) = invert(&cand.affine) else {
                        continue;
                    };
                    let m_rot = m.image.warp(f.image.width, f.image.height, 0.0, |x, y| {
                        let p = apply(&inv_c, Vec2::new(x, y));
                        (p.x, p.y)
                    });
                    let m_rot_mask: Vec<bool> = (0..f.image.height)
                        .flat_map(|y| {
                            let inv = inv_c;
                            let m_ref = &m;
                            (0..f.image.width).map(move |x| {
                                let p = apply(&inv, Vec2::new(x as f64, y as f64));
                                let (ix, iy) = (p.x.round() as i64, p.y.round() as i64);
                                ix >= 0
                                    && iy >= 0
                                    && (ix as usize) < m_ref.image.width
                                    && (iy as usize) < m_ref.image.height
                                    && m_ref.mask[iy as usize * m_ref.image.width + ix as usize]
                            })
                        })
                        .collect();
                    let m_eq = preprocess::clahe(&m_rot, 8, 0.01);
                    let km_eq = features::detect(&m_eq, Some(&m_rot_mask), det_upright);
                    let mpairs = features::match_keypoints(&km_eq, &kf_eq, 0.86);
                    let msrc: Vec<Vec2> = mpairs.iter().map(|(i, _)| km_eq[*i].pos).collect();
                    let mdst: Vec<Vec2> = mpairs.iter().map(|(_, j)| kf_eq[*j].pos).collect();
                    let tol = (opts.ransac_px * 1.375).max(5.5);
                    if let Some((delta, minl)) =
                        fit::ransac(model, &msrc, &mdst, tol, 4000, opts.seed)
                    {
                        let n_inl = minl.iter().filter(|k| **k).count();
                        // Delta from coarse alignment must stay tightly
                        // consistent with the coarse pose and span real tissue.
                        let d_scale = delta[0].hypot(delta[3]);
                        let d_ang = delta[3].atan2(delta[0]).abs().to_degrees();
                        let long = f.image.width.max(f.image.height) as f64;
                        let fc = Vec2::new(f.image.width as f64 * 0.5, f.image.height as f64 * 0.5);
                        let moved_fc = apply(&delta, fc);
                        let d_shift = (moved_fc.x - fc.x).hypot(moved_fc.y - fc.y);
                        let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
                        let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
                        for (pt, &keep) in mdst.iter().zip(&minl) {
                            if keep {
                                min_x = min_x.min(pt.x);
                                max_x = max_x.max(pt.x);
                                min_y = min_y.min(pt.y);
                                max_y = max_y.max(pt.y);
                            }
                        }
                        let span = (max_x - min_x).hypot(max_y - min_y);
                        if n_inl >= 12
                            && (0.92..=1.09).contains(&d_scale)
                            && d_ang <= 10.0
                            && d_shift <= 0.10 * long
                            && span >= 0.20 * long
                            && recovered.as_ref().is_none_or(|r| n_inl > r.inliers.len())
                        {
                            let combined = compose(&delta, &cand.affine);
                            let inl_pts: Vec<(Vec2, Vec2)> = msrc
                                .iter()
                                .zip(&mdst)
                                .zip(&minl)
                                .filter(|(_, k)| **k)
                                .map(|((s, d), _)| {
                                    let s_orig = apply(&inv_c, *s);
                                    (lift(s_orig, m.downsample), lift(*d, f.downsample))
                                })
                                .collect();
                            recovered = Some(Recovered {
                                affine: combined,
                                inliers: inl_pts,
                                matches: mpairs.len(),
                            });
                        }
                    }
                }
            }
            if let Some(rec) = recovered {
                used_coarse_match = true;
                (
                    rec.affine,
                    vec![false; src.len()],
                    Vec::new(),
                    rec.matches,
                    rec.inliers,
                )
            } else {
                let first = cands
                    .first()
                    .map_or_else(|| moments_fit(&f, &m), |c| c.affine);
                (
                    first,
                    vec![false; src.len()],
                    cands,
                    pairs.len(),
                    Vec::new(),
                )
            }
        }
    };
    let n_in = if used_coarse_match {
        fallback_inlier_pairs.len()
    } else {
        inliers.iter().filter(|f| **f).count()
    };
    // Processed moving pixel -> level-0 fixed.
    let to_l0 = |a: &Affine| -> Affine {
        let inv_m =
            invert(&scale_affine(m.downsample)).unwrap_or(patina_types::transform::IDENTITY);
        compose(&scale_affine(f.downsample), &compose(a, &inv_m))
    };
    let mut rigid_l0 = to_l0(&a_proc);

    // Matched features in level-0 pixels, for the error estimate and as
    // landmarks.
    let inlier_pairs: Vec<(Vec2, Vec2)> = if used_coarse_match {
        std::mem::take(&mut fallback_inlier_pairs)
    } else {
        src.iter()
            .zip(&dst)
            .zip(&inliers)
            .filter(|(_, k)| **k)
            .map(|((s, d), _)| (lift(*s, m.downsample), lift(*d, f.downsample)))
            .collect()
    };
    if used_coarse_match {
        notes.push(format!(
            "initial feature matching found too few pairs ({} of {}); matched {} local \
             features after coarse rotation alignment",
            best_raw_inliers,
            pairs.len(),
            n_in
        ));
    }
    let _ = &mut pairs_count;
    let unit_scale = match (
        fixed.info().microns_per_pixel,
        moving.info().microns_per_pixel,
    ) {
        (Some(u), Some(_)) if u > 0.0 => Some(u),
        _ => None,
    };
    let to_unit = |px: f64| unit_scale.map_or(px, |u| px * u);
    let errors = |t: &Transform| -> Vec<f64> {
        inlier_pairs
            .iter()
            .map(|(s, d)| {
                let q = t.forward(*s);
                to_unit((q.x - d.x).hypot(q.y - d.y))
            })
            .collect()
    };

    // Correlation before and after, on the rigid grid.
    let warp_moving = |t: &Transform| -> Gray {
        let (dsf, dsm) = (f.downsample, m.downsample);
        m.image.warp(f.image.width, f.image.height, 0.0, |x, y| {
            let q = Vec2::new((x + 0.5) * dsf, (y + 0.5) * dsf);
            match t.inverse(q) {
                Some(p) => (p.x / dsm - 0.5, p.y / dsm - 0.5),
                None => (-10.0, -10.0),
            }
        })
    };
    let identity_like = Transform::affine(to_l0(&patina_types::transform::IDENTITY));
    let correlation_before =
        gray::correlation(&f.image, &warp_moving(&identity_like), Some(&f.mask));

    let Checkable {
        vopts,
        inside,
        candidates,
        points,
    } = Checkable::new(fixed, moving, &f, &kf);
    let modalities = (f.modality, m.modality);
    let check_of =
        |t: &Transform| validate::check(fixed, moving, t, &inside, &points, modalities, &vopts);
    begin(2, "checking the match")?;
    let mut check = check_of(&Transform::affine(rigid_l0))?;
    let places = refine::places(&candidates, &points, vopts.reach(fixed, moving));
    if n_in > 0 {
        if opts.refine {
            begin(3, "fitting it closer")?;
            let finer = refine::refine(
                fixed, moving, &rigid_l0, model, &inside, &places, modalities, &vopts,
            )?;
            if let Some(finer) = finer {
                let after = check_of(&Transform::affine(finer))?;
                if after.worse_than(&check) {
                    notes.push(
                        "a finer second fit made the checked tissue patches worse; kept the first"
                            .into(),
                    );
                } else {
                    (rigid_l0, check) = (finer, after);
                }
            }
        }
    } else if !coarse_cands.is_empty() {
        begin(3, "fitting it closer")?;
        for (idx, cand) in coarse_cands.iter().enumerate() {
            let mut cand_l0 = to_l0(&cand.affine);
            let mut cand_check = if idx == 0 {
                check.clone()
            } else {
                check_of(&Transform::affine(cand_l0))?
            };
            if opts.refine
                && cand_check.patches.len() >= 4
                && let Some(finer) = refine::refine(
                    fixed, moving, &cand_l0, model, &inside, &places, modalities, &vopts,
                )?
            {
                let after = check_of(&Transform::affine(finer))?;
                if !after.worse_than(&cand_check) {
                    (cand_l0, cand_check) = (finer, after);
                }
            }
            if idx == 0 || check.worse_than(&cand_check) {
                (rigid_l0, check) = (cand_l0, cand_check);
            }
            // Stop early if the primary coarse peak already verified cleanly.
            if check.limit(0.5).is_some() {
                break;
            }
        }
    }
    // Enough places to put a limit on the error, once the slides are known to
    // match. Nothing above was chosen by them.
    if check.median().is_some() {
        begin(4, "measuring the error")?;
        let more = refine::more_checks(
            &candidates,
            &points,
            &places,
            vopts.reach(fixed, moving),
            STATED_PLACES,
        );
        let found = validate::check(
            fixed,
            moving,
            &Transform::affine(rigid_l0),
            &inside,
            &more,
            modalities,
            &vopts,
        )?;
        check.sampled += found.sampled;
        check.patches.extend(found.patches);
    }
    let rigid_t = Transform::affine(rigid_l0);
    let rigid_err = errors(&rigid_t);
    let mut transform = rigid_t.clone();
    let mut final_err = rigid_err.clone();
    let error = check.limit(0.5);
    let status = match error {
        Some(_) => RegistrationStatus::Verified,
        None if n_in == 0 && check.median().is_none() => RegistrationStatus::Failed,
        None => RegistrationStatus::NotVerified,
    };
    if n_in == 0 {
        if status == RegistrationStatus::Failed {
            notes.push(format!(
                "too few reliable feature matches ({} of {}); fell back to whole-slide search, \
                 which did not match enough tissue patches",
                best_raw_inliers,
                pairs.len()
            ));
        } else {
            notes.push(format!(
                "feature matching found too few pairs ({} of {}); aligned by whole-slide \
                 rotation search and confirmed on tissue patches",
                best_raw_inliers,
                pairs.len()
            ));
        }
    }
    let (mut status, mut error, mut error_p90) = (status, error, check.limit(0.9));
    let mut error_before_warp = None;

    if opts.method == Method::NonRigid && status == RegistrationStatus::Failed {
        notes.push(if opts.continue_anyway {
            "the slides could not be matched, and the deformable step was run on the rough guess \
             anyway: it can warp tissue into a convincing wrong answer"
                .into()
        } else {
            "the slides could not be matched, so the deformable step was not run: it would warp \
             tissue to fit a rough guess"
                .to_owned()
        });
    }
    if opts.method == Method::NonRigid
        && (status != RegistrationStatus::Failed || opts.continue_anyway)
    {
        begin(5, "reading more detail")?;
        let (f2, m2) = if opts.non_rigid_dim == opts.rigid_dim {
            (f.clone(), m.clone())
        } else {
            prepare_pair(fixed, moving, opts.non_rigid_dim, opts)?
        };
        let (dsf, dsm) = (f2.downsample, m2.downsample);
        let inv = invert(&rigid_l0)
            .ok_or_else(|| PatinaError::Backend("the rigid transform is singular".into()))?;
        // Rigidly aligned moving image on the fixed grid.
        let moving_rigid = m2.image.warp(f2.image.width, f2.image.height, 0.0, |x, y| {
            let p = apply(&inv, Vec2::new((x + 0.5) * dsf, (y + 0.5) * dsf));
            (p.x / dsm - 0.5, p.y / dsm - 0.5)
        });
        begin(6, "warping the image")?;
        let flow = nonrigid::flow(&f2.image, &moving_rigid, opts.flow);
        // Keep the field where there is tissue in either image; fade to
        // zero over glass, where there is nothing to match.
        let mut field = to_field(&flow, dsf, 128);
        // Bending a rough guess was asked for: there is nothing to compare.
        let mut helps = true;
        begin(7, "checking the deformation")?;
        if status != RegistrationStatus::Failed {
            let warp = Transform::Warp {
                affine: rigid_l0,
                field: field.clone(),
            };
            let all: Vec<Vec2> = points.iter().chain(&places).copied().collect();
            let shifts_of = |t: &Transform| {
                validate::shifts(fixed, moving, t, &inside, &all, modalities, &vopts)
            };
            let finest = vopts.finest(fixed, moving);
            let votes = bend::votes(
                &all,
                &shifts_of(&rigid_t)?,
                &shifts_of(&warp)?,
                finest,
                &vopts,
            );
            helps = bend::helps(&votes, all.len());
            bend::keep_where_better(&mut field, &votes, finest);
        }
        let warp = Transform::Warp {
            affine: rigid_l0,
            field,
        };
        let nr_err = errors(&warp);
        if !helps {
            notes.push(NOT_BENT.into());
        } else {
            transform = warp;
            final_err = nr_err;
            error_before_warp = error.take();
            error_p90 = None;
            if status == RegistrationStatus::Verified {
                status = RegistrationStatus::NotVerified;
            }
            notes.push(
                "a deformable result cannot be verified automatically: the field was fitted to \
                 the same tissue detail a check would compare"
                    .into(),
            );
        }
    }
    go_on(progress)?;
    let correlation_after = gray::correlation(&f.image, &warp_moving(&transform), Some(&f.mask));
    if check.patches.len() < check.sampled {
        notes.push(format!(
            "{} of {} places in the tissue could be matched between the slides; the others are \
             unverified and may be off by more",
            check.patches.len(),
            check.sampled
        ));
    }
    let known = |v: &[f64]| (!v.is_empty()).then(|| fit::median(v));

    Ok(Registration {
        method: opts.method,
        transform,
        matches: pairs.len(),
        inliers: n_in,
        status,
        rigid_residual: known(&rigid_err),
        fit_residual: known(&final_err),
        error,
        error_p90,
        error_before_warp,
        resolution: check.resolution(),
        check,
        error_unit: if unit_scale.is_some() { "um" } else { "px" }.into(),
        correlation_before,
        correlation_after,
        landmarks: spread(&inlier_pairs, 60),
        seconds: t0.elapsed().as_secs_f64(),
        notes,
    })
}

/// Why a non-rigid registration can come back rigid.
const NOT_BENT: &str = "kept the rigid result: deformable registration did not clearly bring \
     the nuclei closer together";

/// Places in the tissue [`register`] judges its steps at.
const CHECK_PLACES: usize = 40;

/// Places the stated error is measured at, [`CHECK_PLACES`] included. The more
/// there are, the closer the limit comes to the error itself: with 40 it is
/// the 26th smallest shift, with 120 the 70th.
const STATED_PLACES: usize = 120;

/// Sample a processed-grid flow onto a coarse field in fixed level-0
/// pixels, at most `max_nodes` nodes on the longer side.
fn to_field(flow: &nonrigid::Flow, ds: f64, max_nodes: usize) -> DisplacementField {
    let (w, h) = (flow.dx.width, flow.dx.height);
    let step = (w.max(h).div_ceil(max_nodes)).max(1);
    let cols = (w - 1) / step + 1;
    let rows = (h - 1) / step + 1;
    let mut field = DisplacementField::zeros(
        cols,
        rows,
        [0.5 * ds, 0.5 * ds],
        [step as f64 * ds, step as f64 * ds],
    );
    // Average over each node's neighbourhood rather than point-sampling.
    let dx = flow.dx.blur(step as f32 * 0.5);
    let dy = flow.dy.blur(step as f32 * 0.5);
    for r in 0..rows {
        for c in 0..cols {
            let (x, y) = ((c * step).min(w - 1), (r * step).min(h - 1));
            field.dx[r * cols + c] = (f64::from(dx.get(x, y)) * ds) as f32;
            field.dy[r * cols + c] = (f64::from(dy.get(x, y)) * ds) as f32;
        }
    }
    field
}

/// Up to `n` pairs spread over the fixed slide (farthest-point sampling).
fn spread(pairs: &[(Vec2, Vec2)], n: usize) -> Vec<PointPair> {
    let at: Vec<Vec2> = pairs.iter().map(|p| p.1).collect();
    farthest(&at, &[], n)
        .into_iter()
        .map(|i| PointPair {
            moving: [pairs[i].0.x, pairs[i].0.y],
            fixed: [pairs[i].1.x, pairs[i].1.y],
        })
        .collect()
}

/// Up to `n` of `points`, by index, each the farthest from those before it
/// and from `taken`.
fn farthest(points: &[Vec2], taken: &[Vec2], n: usize) -> Vec<usize> {
    let mut chosen: Vec<usize> = Vec::new();
    let gap = |a: &Vec2, b: &Vec2| (a.x - b.x).hypot(a.y - b.y);
    let mut dist: Vec<f64> = points
        .iter()
        .map(|p| {
            taken
                .iter()
                .map(|t| gap(p, t))
                .fold(f64::INFINITY, f64::min)
        })
        .collect();
    let next_of = |dist: &[f64]| (0..dist.len()).max_by(|&a, &b| dist[a].total_cmp(&dist[b]));
    let mut next = if taken.is_empty() {
        (!points.is_empty()).then_some(0)
    } else {
        next_of(&dist)
    };
    while let Some(i) = next.filter(|i| chosen.len() < n && dist[*i] > 0.0) {
        chosen.push(i);
        for (d, p) in dist.iter_mut().zip(points) {
            *d = d.min(gap(p, &points[i]));
        }
        next = next_of(&dist);
    }
    chosen
}

/// Rough fallback: align the weighted centroids and principal axes of the
/// two processed images inside their tissue masks (processed moving ->
/// processed fixed).
fn moments_fit(f: &Prepared, m: &Prepared) -> Affine {
    let moments = |p: &Prepared| {
        let g = &p.image;
        let use_mask = p.mask.iter().any(|&k| k);
        let weight = |x: usize, y: usize| {
            if use_mask && !p.mask[y * g.width + x] {
                0.0
            } else {
                f64::from(g.get(x, y))
            }
        };
        let (mut s, mut sx, mut sy) = (0.0, 0.0, 0.0);
        for y in 0..g.height {
            for x in 0..g.width {
                let v = weight(x, y);
                s += v;
                sx += v * x as f64;
                sy += v * y as f64;
            }
        }
        let (cx, cy) = (sx / s.max(1e-9), sy / s.max(1e-9));
        let (mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0);
        for y in 0..g.height {
            for x in 0..g.width {
                let v = weight(x, y);
                let (dx, dy) = (x as f64 - cx, y as f64 - cy);
                xx += v * dx * dx;
                yy += v * dy * dy;
                xy += v * dx * dy;
            }
        }
        (cx, cy, 0.5 * (2.0 * xy).atan2(xx - yy))
    };
    let (fx, fy, fa) = moments(f);
    let (mx, my, ma) = moments(m);
    // Both images are processed at the same microns per pixel.
    let r = patina_types::transform::similarity(1.0, fa - ma, 0.0, 0.0);
    let c = apply(&r, Vec2::new(mx, my));
    [r[0], r[1], fx - c.x, r[3], r[4], fy - c.y]
}
