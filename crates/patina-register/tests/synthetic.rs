//! Registration of synthetic H&E-like slides against known transforms.
//! Runs everywhere (no test data needed).

mod common;

use common::{MemorySlide, Tissue};
use patina_core::Vec2;
use patina_core::transform::{apply, similarity};
use patina_register::{Method, Options, fit, register};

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
    // N31: the reported error is never finer than the check can measure,
    // nor than the slide's pixels, and the similarity fit, which cannot
    // follow the bump, says so.
    for r in [&rigid, &reg] {
        assert!(r.resolution >= MPP, "{r:?}");
        assert!(r.error >= r.resolution && r.error_p90 >= r.error, "{r:?}");
    }
    assert!(
        rigid.error >= fit::median(&er) / 3.0 && rigid.error_p90 >= fit::median(&er),
        "rigid reported {} (p90 {}) um, true median {} um",
        rigid.error,
        rigid.error_p90,
        fit::median(&er)
    );
    assert!(
        reg.notes.iter().any(|n| n.contains("optimistic")),
        "{:?}",
        reg.notes
    );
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

#[test]
fn demo_slide_pair_registers_to_its_known_transform() {
    use patina_core::SyntheticSource;
    let fixed = SyntheticSource::demo();
    let moving = SyntheticSource::demo_moved();
    let reg = register(&fixed, &moving, &Options::default()).unwrap();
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
        "demo pair: true median {:.1} um, p90 {:.1} um; estimated {:.1} um",
        fit::median(&errs),
        fit::quantile(&errs, 0.9),
        reg.error
    );
    // Registered at about 120 level-0 pixels per processed pixel (30 µm).
    assert!(
        fit::median(&errs) < 30.0,
        "median {} um",
        fit::median(&errs)
    );
}
