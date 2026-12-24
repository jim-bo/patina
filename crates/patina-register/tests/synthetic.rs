//! Registration of synthetic H&E-like slides against known transforms.
//! Runs everywhere (no test data needed).

mod common;

use common::{MemorySlide, Tissue};
use patina_core::Vec2;
use patina_core::analysis::{CANCELLED, Progress};
use patina_core::project::RegistrationStatus;
use patina_core::transform::{apply, similarity};
use patina_register::{Method, Options, fit, register, register_with};

const W: usize = 1400;
const H: usize = 1100;
const MPP: f64 = 0.5;

/// The true moving -> fixed map: a similarity, then a smooth bump.
fn truth(p: Vec2, non_rigid: bool) -> Vec2 {
    let a = similarity(1.0, 0.12, 60.0, -35.0);
    let q = apply(&a, p);
    if !non_rigid {
        return q;
    }
    let (cx, cy) = (W as f64 * 0.5, H as f64 * 0.5);
    let g = (-((q.x - cx).powi(2) + (q.y - cy).powi(2)) / (2.0 * 250.0f64.powi(2))).exp();
    Vec2::new(q.x + 14.0 * g, q.y - 9.0 * g)
}

fn pair(non_rigid: bool) -> (MemorySlide, MemorySlide, Tissue) {
    let tissue = Tissue::new(W as f64, H as f64, 99);
    let fixed = MemorySlide::new(W, H, MPP, |x, y| tissue.at(x, y));
    let moving = MemorySlide::new(W, H, MPP, |x, y| {
        let q = truth(Vec2::new(x, y), non_rigid);
        tissue.at(q.x, q.y)
    });
    (fixed, moving, tissue)
}

/// Errors (microns) at points inside the tissue.
fn errors(t: &patina_core::Transform, non_rigid: bool) -> Vec<f64> {
    let mut out = Vec::new();
    for i in 3..12 {
        for j in 3..12 {
            let p = Vec2::new(W as f64 * i as f64 / 15.0, H as f64 * j as f64 / 15.0);
            let want = truth(p, non_rigid);
            let got = t.forward(p);
            out.push((got.x - want.x).hypot(got.y - want.y) * MPP);
        }
    }
    out
}

/// Errors (microns) of a fit to the bumped pair over the whole tissue, edges
/// included, as the check samples it.
fn errors_in_all_tissue(t: &patina_core::Transform) -> Vec<f64> {
    let (w, h) = (W as f64, H as f64);
    let mut out = Vec::new();
    for i in 0..60 {
        for j in 0..60 {
            let p = Vec2::new(w * f64::from(i) / 60.0, h * f64::from(j) / 60.0);
            let want = truth(p, true);
            let (x, y) = (want.x / w - 0.5, want.y / h - 0.5);
            // `Tissue` is this oval.
            if (x / 0.42).powi(2) + (y / 0.4).powi(2) < 1.0 {
                let got = t.forward(p);
                out.push((got.x - want.x).hypot(got.y - want.y) * MPP);
            }
        }
    }
    out
}

#[test]
fn similarity_recovers_a_rotation() {
    let (fixed, moving, _) = pair(false);
    let reg = register(
        &fixed,
        &moving,
        &Options {
            method: Method::Similarity,
            ..Options::default()
        },
    )
    .unwrap();
    let e = errors(&reg.transform, false);
    assert!(reg.inliers >= 20, "{reg:?}");
    assert!(fit::median(&e) < 1.0, "median error {} um", fit::median(&e));
    assert_eq!(reg.error_unit, "um");
    assert!(!reg.landmarks.is_empty());
}

/// Cancelled at each step in turn, it ends there and gives no result.
#[test]
fn a_cancelled_registration_stops() {
    let (fixed, moving, _) = pair(false);
    let all = Progress::new();
    register_with(&fixed, &moving, &Options::default(), &all).unwrap();
    assert_eq!(all.message(), "measuring the error");
    for step in 0..5 {
        let progress = Progress::new();
        let stopped = std::thread::scope(|s| {
            let run = s.spawn(|| register_with(&fixed, &moving, &Options::default(), &progress));
            while progress.counts() < (step, 5) {
                std::thread::yield_now();
            }
            progress.cancel();
            run.join().unwrap()
        });
        let e = stopped.expect_err("it went on to the end").to_string();
        assert!(e.contains(CANCELLED), "{e}");
        assert!(progress.counts().0 < 5);
    }
}

#[test]
fn non_rigid_recovers_a_bump() {
    let (fixed, moving, _) = pair(true);
    let rigid = register(
        &fixed,
        &moving,
        &Options {
            method: Method::Similarity,
            ..Options::default()
        },
    )
    .unwrap();
    let reg = register(
        &fixed,
        &moving,
        &Options {
            method: Method::NonRigid,
            ..Options::default()
        },
    )
    .unwrap();
    let (er, en) = (errors(&rigid.transform, true), errors(&reg.transform, true));
    assert_eq!(reg.transform.kind(), "warp");
    assert!(
        fit::quantile(&en, 0.9) < 0.5 * fit::quantile(&er, 0.9),
        "non-rigid p90 {} um vs rigid {} um",
        fit::quantile(&en, 0.9),
        fit::quantile(&er, 0.9)
    );
    assert!(fit::median(&en) < 1.5, "median {} um", fit::median(&en));
    assert!(reg.correlation_after > rigid.correlation_after);
    let all = errors_in_all_tissue(&rigid.transform);
    // N31: the reported error is never finer than the check can measure,
    // nor than the slide's pixels, and the similarity fit, which cannot
    // follow the bump, says so.
    assert_eq!(rigid.status, RegistrationStatus::Verified, "{rigid:?}");
    let (error, p90) = (rigid.error.unwrap(), rigid.error_p90.unwrap());
    assert!(rigid.resolution >= MPP && error >= rigid.resolution && p90 >= error);
    assert!(
        error >= fit::median(&all) && p90 >= fit::quantile(&all, 0.9),
        "rigid reported {error} (p90 {p90}) um, true median {} (p90 {}) um",
        fit::median(&all),
        fit::quantile(&all, 0.9)
    );
    // The warp is good, but nothing independent says so.
    assert_eq!(reg.status, RegistrationStatus::NotVerified, "{reg:?}");
    assert_eq!((reg.error, reg.error_p90), (None, None));
    assert_eq!(reg.error_before_warp, rigid.error);
}

/// A slide that was only turned has nothing to bend: the rigid result is
/// kept, with its error.
#[test]
fn a_slide_that_was_only_turned_is_not_bent() {
    let (fixed, moving, _) = pair(false);
    let opts = Options {
        method: Method::NonRigid,
        ..Options::default()
    };
    let r = register(&fixed, &moving, &opts).unwrap();
    assert_eq!(r.transform.kind(), "affine", "{:?}", r.notes);
    assert_eq!(r.status, RegistrationStatus::Verified, "{r:?}");
    assert!(r.error.is_some() && r.error_before_warp.is_none());
    assert!(r.notes.iter().any(|n| n.contains("kept the rigid result")));
}

/// Two different tissues with the same outline, which the rough guess lines
/// up: no error is invented, and nothing is bent to fit
/// unless asked.
#[test]
fn slides_that_do_not_match_fail_without_an_error() {
    let slide = |seed| {
        let t = Tissue::new(W as f64, H as f64, seed);
        MemorySlide::new(W, H, MPP, |x, y| t.at(x, y))
    };
    let (fixed, moving) = (slide(1), slide(2));
    for (continue_anyway, kind) in [(false, "affine"), (true, "warp")] {
        let opts = Options {
            method: Method::NonRigid,
            continue_anyway,
            ..Options::default()
        };
        let r = register(&fixed, &moving, &opts).unwrap();
        assert_eq!(r.status, RegistrationStatus::Failed, "{r:?}");
        assert_eq!((r.error, r.error_p90, r.fit_residual), (None, None, None));
        assert_eq!(r.transform.kind(), kind, "{:?}", r.notes);
    }
}

/// The check measures a shift put in on purpose, also one well beyond what
/// its finest scale can reach, and gives no number for a hopeless one.
#[test]
fn the_check_measures_a_shift_put_in_on_purpose() {
    use patina_register::validate::{Inside, ValidateOptions, check};
    let (fixed, moving, _) = pair(false);
    let brightfield = patina_register::Modality::Brightfield;
    let inside =
        Inside::new(&patina_register::preprocess::prepare(&fixed, 2.0, brightfield).unwrap());
    let points: Vec<Vec2> = (3..9)
        .flat_map(|i| (3..8).map(move |j| (i, j)))
        .map(|(i, j)| Vec2::new(W as f64 * i as f64 / 12.0, H as f64 * j as f64 / 11.0))
        .collect();
    let measured = |um: f64| {
        let px = um / MPP;
        let t = patina_core::Transform::affine(similarity(1.0, 0.12, 60.0 + px, -35.0));
        check(
            &fixed,
            &moving,
            &t,
            &inside,
            &points,
            (brightfield, brightfield),
            &ValidateOptions {
                um_per_px: MPP,
                ..Default::default()
            },
        )
        .unwrap()
        .median()
    };
    for um in [5.0, 40.0] {
        let got = measured(um).unwrap();
        assert!((got - um).abs() < 0.1 * um + 1.0, "{um} um read as {got}");
    }
    assert_eq!(measured(400.0), None);
}

/// Exports of an aligned slide fill the corners with black: that is not
/// tissue, and must not hide the tissue there is.
#[test]
fn black_fill_is_not_tissue() {
    let (fixed, _, tissue) = pair(false);
    let moving = MemorySlide::new(W, H, MPP, |x, y| {
        if x + y < 330.0 || x > W as f64 - 60.0 {
            return [0; 3];
        }
        let q = truth(Vec2::new(x, y), false);
        tissue.at(q.x, q.y)
    });
    let r = register(&fixed, &moving, &Options::default()).unwrap();
    assert_eq!(r.status, RegistrationStatus::Verified, "{r:?}");
    assert!(fit::median(&errors(&r.transform, false)) < 1.0);
}

#[test]
fn landmark_fit_reports_residuals() {
    let pts = [
        (100.0, 100.0),
        (900.0, 150.0),
        (500.0, 800.0),
        (1200.0, 900.0),
    ];
    let pairs: Vec<patina_register::PointPair> = pts
        .iter()
        .map(|&(x, y)| {
            let q = truth(Vec2::new(x, y), false);
            patina_register::PointPair {
                moving: [x, y],
                fixed: [q.x, q.y],
            }
        })
        .collect();
    let (m, r) = patina_register::fit_landmarks(&pairs, fit::Model::Affine).unwrap();
    assert!(r.iter().all(|e| *e < 1e-6));
    let want = similarity(1.0, 0.12, 60.0, -35.0);
    for (a, b) in m.iter().zip(&want) {
        assert!((a - b).abs() < 1e-6);
    }
    assert!(patina_register::fit_landmarks(&pairs[..2], fit::Model::Affine).is_err());
}

/// A whole slide of 30 x 20 mm, whose features are matched at 30 µm a pixel:
/// the second fit brings the error down to about a pixel of the check, and
/// the check sees it.
#[test]
fn demo_slide_pair_registers_to_its_known_transform() {
    use patina_core::SyntheticSource;
    let fixed = SyntheticSource::demo();
    let moving = SyntheticSource::demo_moved();
    let run = |refine| {
        let opts = Options {
            refine,
            ..Options::default()
        };
        let reg = register(&fixed, &moving, &opts).unwrap();
        let mut errs = Vec::new();
        for i in 1..8 {
            for j in 1..8 {
                let p = Vec2::new(120_000.0 * i as f64 / 8.0, 80_000.0 * j as f64 / 8.0);
                let want = apply(&SyntheticSource::DEMO_MOVED, p);
                let got = reg.transform.forward(p);
                errs.push((got.x - want.x).hypot(got.y - want.y) * 0.25);
            }
        }
        eprintln!(
            "demo pair: true median {:.2} um, p90 {:.2} um; estimated {:.1?} um; {:?}",
            fit::median(&errs),
            fit::quantile(&errs, 0.9),
            reg.error,
            reg.notes
        );
        (fit::median(&errs), reg.error)
    };
    let ((first, _), (second, stated)) = (run(false), run(true));
    assert!(first < 30.0, "median {first} um");
    assert!(
        second < 1.0 && second < 0.5 * first,
        "{first} um, then {second} um"
    );
    assert!(stated.unwrap() >= second);
}
