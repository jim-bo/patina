//! Accuracy on the Orion CRC01 registration pairs, when they are on this
//! machine (see `common::orion_dir`). Skipped otherwise: the images'
//! licence is not stated, so they are not committed or fetched in CI.
//!
//! Targets come from `pairs.json` (`target_error_um`): two pixels for the
//! synthetic warps, 2 µm for the same-section H&E and IF.

mod common;

use patina_register::{Method, Options, fit, register};

type Reported = (Option<f64>, Option<f64>);

fn run(region: &str, fixed: &str, moving: &str, method: Method) -> Option<(Vec<f64>, Reported)> {
    // (true errors at the landmarks in µm, the error the registration reported)
    let dir = common::orion_dir()?.join(region);
    let f = patina_slide::open(dir.join(fixed)).unwrap();
    let m = patina_slide::open(dir.join(moving)).unwrap();
    let um = f.info().microns_per_pixel.unwrap();
    let reg = register(
        f.as_ref(),
        m.as_ref(),
        &Options {
            method,
            ..Options::default()
        },
    )
    .unwrap();
    let marks = common::landmarks(&dir.join("landmarks.csv"));
    let errors = if moving.contains("warped") {
        marks
            .iter()
            .map(|(mv, fx)| {
                let q = reg.transform.forward(*mv);
                (q.x - fx.x).hypot(q.y - fx.y) * um
            })
            .collect()
    } else {
        // Same section, pre-registered: the truth is the identity. Test at
        // the landmarks' fixed positions, which are in tissue.
        marks
            .iter()
            .map(|(_, fx)| {
                let q = reg.transform.forward(*fx);
                (q.x - fx.x).hypot(q.y - fx.y) * um
            })
            .collect::<Vec<f64>>()
    };
    eprintln!(
        "{region} {fixed} <- {moving} ({}): reported {:.3?} (p90 {:.3?}) {} checks {} floor {:.2}; true median {:.2} um, p90 {:.2} um, max {:.2} um, {:.1} s",
        method.name(),
        reg.error,
        reg.error_p90,
        reg.error_unit,
        reg.check.patches.len(),
        reg.resolution,
        fit::median(&errors),
        fit::quantile(&errors, 0.9),
        errors.iter().copied().fold(0.0, f64::max),
        reg.seconds
    );
    Some((errors, (reg.error, reg.error_p90)))
}

fn check(region: &str, fixed: &str, moving: &str, method: Method, median_um: f64, p90_um: f64) {
    let Some((e, reported)) = run(region, fixed, moving, method) else {
        eprintln!("Orion registration pairs not found; skipping (set PATINA_REGISTRATION_DATA)");
        return;
    };
    honest(method, &e, reported);
    assert!(fit::median(&e) < median_um, "median {} um", fit::median(&e));
    assert!(
        fit::quantile(&e, 0.9) < p90_um,
        "p90 {} um",
        fit::quantile(&e, 0.9)
    );
}

/// The error a registration reports is not far below the true one (N31:
/// it once said 0.006 µm on 0.325 µm pixels): its median within a factor
/// of three of the true median, and its p90 no better than that median.
///
/// A non-rigid result reports no error at all: nothing independent supports
/// one.
fn honest(method: Method, truth: &[f64], reported: Reported) {
    if method == Method::NonRigid {
        assert_eq!(reported, (None, None));
        return;
    }
    // An unknown 90th percentile is honest: too few places matched.
    let (median, p90) = (reported.0.unwrap(), reported.1.unwrap_or(f64::INFINITY));
    let t = fit::median(truth);
    assert!(
        median >= t / 3.0 && p90 >= t,
        "reported {median:.3} (p90 {p90:.3}) um, true median {t:.3} um"
    );
}

/// A similarity fit cannot follow the synthetic non-rigid warp; it must
/// not claim it did. No accuracy target, only an honest report.
#[test]
fn similarity_on_a_warped_pair_says_how_far_off_it_is() {
    for region in ["orion-crc01-tile", "orion-crc01-whole"] {
        let Some((e, reported)) = run(
            region,
            "he.ome.tif",
            "he-warped.ome.tif",
            Method::Similarity,
        ) else {
            return;
        };
        honest(Method::Similarity, &e, reported);
    }
}

#[test]
fn tile_he_to_warped_he() {
    check(
        "orion-crc01-tile",
        "he.ome.tif",
        "he-warped.ome.tif",
        Method::NonRigid,
        0.65,
        1.3,
    );
}

#[test]
fn tile_if_to_warped_he() {
    check(
        "orion-crc01-tile",
        "if.ome.tif",
        "he-warped.ome.tif",
        Method::NonRigid,
        1.3,
        2.6,
    );
}

#[test]
fn tile_same_section_he_to_if() {
    check(
        "orion-crc01-tile",
        "if.ome.tif",
        "he.ome.tif",
        Method::Similarity,
        2.0,
        4.0,
    );
}

#[test]
fn whole_he_to_warped_he() {
    check(
        "orion-crc01-whole",
        "he.ome.tif",
        "he-warped.ome.tif",
        Method::NonRigid,
        20.8,
        41.6,
    );
}

#[test]
fn whole_if_to_warped_he() {
    check(
        "orion-crc01-whole",
        "if.ome.tif",
        "he-warped.ome.tif",
        Method::NonRigid,
        41.6,
        83.2,
    );
}

#[test]
fn whole_same_section_he_to_if() {
    check(
        "orion-crc01-whole",
        "if.ome.tif",
        "he.ome.tif",
        Method::Similarity,
        20.8,
        41.6,
    );
}
