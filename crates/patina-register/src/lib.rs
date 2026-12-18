//! Slide registration for Patina, in pure Rust.
//!
//! * [`fit_landmarks`]: a transform from matching points clicked on two
//!   slides, with the residual of each pair in microns.
//! * [`register`]: automatic alignment of two slides following VALIS's
//!   method (Gatenbee et al. 2023; see `NOTICE-VALIS.md`): process both
//!   slides into comparable single-channel images, normalise their
//!   intensities, match features and fit a similarity (or rigid, or
//!   affine) transform with RANSAC, then optionally compute a smooth dense
//!   displacement field for non-rigid alignment. The error estimate is the
//!   median distance between matched features after alignment, VALIS's
//!   rTRE.
//!
//! All transforms map level-0 pixels of the **moving** slide onto level-0
//! pixels of the **fixed** slide (see [`patina_core::Transform`]).

pub mod features;
pub mod fit;
pub mod gray;
pub mod nonrigid;
pub mod preprocess;
pub mod validate;

use std::time::Instant;

pub use patina_core::PointPair;
use patina_core::transform::{Affine, apply, compose, invert};
use patina_core::{DisplacementField, PatinaError, TileSource, Transform, Vec2};
use serde::{Deserialize, Serialize};

pub use fit::Model;
pub use gray::Gray;
pub use preprocess::{Modality, Prepared};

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
    /// Median distance between matched features after the rigid step and
    /// after the whole registration (VALIS's rTRE), in microns when both
    /// slides have a pixel size (else in fixed-slide pixels). Measured at
    /// the matching resolution, so an upper bound on whole slides.
    pub rigid_error: f64,
    pub feature_error: f64,
    /// Estimated error: median and 90th percentile of the remaining shift
    /// in tissue patches checked at near-cell resolution ([`validate`]),
    /// never below `resolution`; the feature distances when too few
    /// patches could be checked. A self-check, not a validation against
    /// ground truth.
    pub error: f64,
    pub error_p90: f64,
    /// Patches checked for `error`, and their resolution in µm per pixel.
    pub checks: usize,
    pub check_um_per_px: f64,
    /// The finest error the check can measure (in `error_unit`): `error`
    /// and `error_p90` are never below it, and at it mean "at most this".
    #[serde(default)]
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

/// Downsamples (level-0 pixels per processed pixel) for both slides so the
/// longer of the two fits `dim` and, when both have pixel sizes, processed
/// pixels are the same size in microns.
fn downsamples(fixed: &dyn TileSource, moving: &dyn TileSource, dim: usize) -> (f64, f64) {
    let (fi, mi) = (fixed.info(), moving.info());
    let long = |i: &patina_core::SlideInfo| i.width().max(i.height()) as f64;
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

/// Automatically register `moving` onto `fixed`.
pub fn register(
    fixed: &dyn TileSource,
    moving: &dyn TileSource,
    opts: &Options,
) -> Result<Registration, PatinaError> {
    let t0 = Instant::now();
    let mut notes = Vec::new();
    let (f, m) = prepare_pair(fixed, moving, opts.rigid_dim, opts)?;

    // Rigid step: features, matches, RANSAC.
    let det = features::DetectOptions::default();
    let kf = features::detect(&f.image, Some(&f.mask), det);
    let km = features::detect(&m.image, Some(&m.mask), det);
    let pairs = features::match_keypoints(&km, &kf, 0.9);
    let src: Vec<Vec2> = pairs.iter().map(|(i, _)| km[*i].pos).collect();
    let dst: Vec<Vec2> = pairs.iter().map(|(_, j)| kf[*j].pos).collect();
    let model = opts.method.model();
    let fitted = fit::ransac(model, &src, &dst, opts.ransac_px, 4000, opts.seed);
    let (a_proc, inliers) = match fitted {
        Some((a, inl)) if inl.iter().filter(|f| **f).count() >= 8 => (a, inl),
        _ => {
            notes.push(format!(
                "too few reliable feature matches ({} of {}); fell back to aligning tissue \
                 centres and principal axes, which is only a rough guess",
                fitted
                    .as_ref()
                    .map_or(0, |(_, inl)| inl.iter().filter(|f| **f).count()),
                pairs.len()
            ));
            (moments_fit(&f, &m), vec![false; src.len()])
        }
    };
    let n_in = inliers.iter().filter(|f| **f).count();
    // Processed moving pixel -> level-0 fixed.
    let to_l0 = |a: &Affine| -> Affine {
        let inv_m = invert(&scale_affine(m.downsample)).unwrap_or(patina_core::transform::IDENTITY);
        compose(&scale_affine(f.downsample), &compose(a, &inv_m))
    };
    let rigid_l0 = to_l0(&a_proc);

    // Matched features in level-0 pixels, for the error estimate and as
    // landmarks.
    let lift = |p: Vec2, ds: f64| Vec2::new((p.x + 0.5) * ds, (p.y + 0.5) * ds);
    let inlier_pairs: Vec<(Vec2, Vec2)> = src
        .iter()
        .zip(&dst)
        .zip(&inliers)
        .filter(|(_, k)| **k)
        .map(|((s, d), _)| (lift(*s, m.downsample), lift(*d, f.downsample)))
        .collect();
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
    let rigid_t = Transform::affine(rigid_l0);
    let rigid_err = errors(&rigid_t);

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
    let identity_like = Transform::affine(to_l0(&patina_core::transform::IDENTITY));
    let correlation_before =
        gray::correlation(&f.image, &warp_moving(&identity_like), Some(&f.mask));
    let mut transform = rigid_t.clone();
    let mut final_err = rigid_err.clone();

    if opts.method == Method::NonRigid {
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
        let flow = nonrigid::flow(&f2.image, &moving_rigid, opts.flow);
        // Keep the field where there is tissue in either image; fade to
        // zero over glass, where there is nothing to match.
        let field = to_field(&flow, dsf, 128);
        let warp = Transform::Warp {
            affine: rigid_l0,
            field,
        };
        let nr_err = errors(&warp);
        if fit::median(&nr_err) <= fit::median(&rigid_err) * 1.05 || inlier_pairs.is_empty() {
            transform = warp;
            final_err = nr_err;
        } else {
            notes.push(format!(
                "the non-rigid field made matched features worse (median {:.2} vs {:.2}); \
                 kept the rigid result",
                fit::median(&nr_err),
                fit::median(&rigid_err)
            ));
        }
    }
    let correlation_after = gray::correlation(&f.image, &warp_moving(&transform), Some(&f.mask));

    // Check the result at close to cell resolution, at matched features
    // spread over the tissue.
    let processed_um = unit_scale.map_or(f.downsample, |u| u * f.downsample);
    let vopts = validate::ValidateOptions {
        um_per_px: (processed_um / 12.0).max(0.25),
        ..Default::default()
    };
    // At every fixed-slide feature, not only the matches the fit kept:
    // RANSAC inliers are by definition where the fit is good, so checking
    // only there overstates accuracy (N31).
    let at_features: Vec<(Vec2, Vec2)> = kf
        .iter()
        .map(|k| {
            let p = lift(k.pos, f.downsample);
            (p, p)
        })
        .collect();
    let points: Vec<Vec2> = spread(&at_features, 24)
        .iter()
        .map(|p| Vec2::new(p.fixed[0], p.fixed[1]))
        .collect();
    let checks = validate::measure(fixed, moving, &transform, &points, &vopts)?;
    let check_errors: Vec<f64> = checks.iter().map(|c| c.error).collect();
    // The check cannot see a shift finer than one of its own pixels (or
    // the slides'): below that, sub-pixel peaks are noise, not accuracy.
    // (In fixed-slide pixels when the slides have no pixel size.)
    let resolution = match unit_scale {
        Some(_) => vopts
            .um_per_px
            .max(fixed.info().microns_per_pixel.unwrap_or(0.0))
            .max(moving.info().microns_per_pixel.unwrap_or(0.0)),
        None => vopts.um_per_px.max(1.0),
    };
    let (error, error_p90) = if check_errors.len() >= 5 {
        let mut p90 = fit::quantile(&check_errors, 0.9).max(resolution);
        // Patches the check could not match may be off by more than it
        // searches: with many of them, the tail is at least that far.
        if check_errors.len() * 3 < points.len() * 2 {
            let reach = vopts.search as f64 * resolution;
            notes.push(format!(
                "only {} of {} tissue patches could be matched; the others may be off by more \
                 than the check searches ({reach:.1} {}), so the error may be larger",
                check_errors.len(),
                points.len(),
                if unit_scale.is_some() { "µm" } else { "px" }
            ));
            p90 = p90.max(reach);
        }
        (fit::median(&check_errors).max(resolution), p90)
    } else {
        notes.push(format!(
            "only {} tissue patches could be checked at {:.2} µm/px; the error shown is the \
             feature distance, an upper bound",
            check_errors.len(),
            vopts.um_per_px
        ));
        (fit::median(&final_err), fit::quantile(&final_err, 0.9))
    };
    if opts.method == Method::NonRigid {
        notes.push(
            "the non-rigid field was fitted to the same tissue detail the check compares, so \
             the estimate is optimistic; check it against landmarks you place"
                .into(),
        );
    }

    Ok(Registration {
        method: opts.method,
        transform,
        matches: pairs.len(),
        inliers: n_in,
        rigid_error: fit::median(&rigid_err),
        feature_error: fit::median(&final_err),
        error,
        error_p90,
        checks: check_errors.len(),
        check_um_per_px: vopts.um_per_px,
        resolution,
        error_unit: if unit_scale.is_some() { "um" } else { "px" }.into(),
        correlation_before,
        correlation_after,
        landmarks: spread(&inlier_pairs, 60),
        seconds: t0.elapsed().as_secs_f64(),
        notes,
    })
}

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
    let mut chosen: Vec<usize> = Vec::new();
    let mut dist = vec![f64::INFINITY; pairs.len()];
    if pairs.is_empty() {
        return Vec::new();
    }
    let mut next = 0;
    while chosen.len() < n.min(pairs.len()) {
        chosen.push(next);
        let c = pairs[next].1;
        for (i, (_, d)) in pairs.iter().enumerate() {
            dist[i] = dist[i].min((d.x - c.x).hypot(d.y - c.y));
        }
        next = (0..pairs.len())
            .max_by(|&a, &b| dist[a].total_cmp(&dist[b]))
            .unwrap_or(0);
        if dist[next] == 0.0 {
            break;
        }
    }
    chosen
        .into_iter()
        .map(|i| PointPair {
            moving: [pairs[i].0.x, pairs[i].0.y],
            fixed: [pairs[i].1.x, pairs[i].1.y],
        })
        .collect()
}

/// Rough fallback: align the weighted centroids and principal axes of the
/// two processed images (processed moving -> processed fixed).
fn moments_fit(f: &Prepared, m: &Prepared) -> Affine {
    let moments = |p: &Prepared| {
        let g = &p.image;
        let (mut s, mut sx, mut sy) = (0.0, 0.0, 0.0);
        for y in 0..g.height {
            for x in 0..g.width {
                let v = f64::from(g.get(x, y));
                s += v;
                sx += v * x as f64;
                sy += v * y as f64;
            }
        }
        let (cx, cy) = (sx / s.max(1e-9), sy / s.max(1e-9));
        let (mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0);
        for y in 0..g.height {
            for x in 0..g.width {
                let v = f64::from(g.get(x, y));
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
    let r = patina_core::transform::similarity(1.0, fa - ma, 0.0, 0.0);
    let c = apply(&r, Vec2::new(mx, my));
    [r[0], r[1], fx - c.x, r[3], r[4], fy - c.y]
}
