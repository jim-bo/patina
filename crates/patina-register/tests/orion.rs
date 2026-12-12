//! Accuracy on the Orion CRC01 registration pairs, when they are on this
//! machine (see `common::orion_dir`). Skipped otherwise: the images'
//! licence is not stated, so they are not committed or fetched in CI.
//!
//! Targets come from `pairs.json` (`target_error_um`): two pixels for the
//! synthetic warps, 2 µm for the same-section H&E and IF.

mod common;

use patina_register::{Method, Options, fit, register};

fn run(region: &str, fixed: &str, moving: &str, method: Method) -> Option<(Vec<f64>, f64)> {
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
        "{region} {fixed} <- {moving} ({}): median {:.2} um, p90 {:.2} um, max {:.2} um, {:.1} s",
        method.name(),
        fit::median(&errors),
        fit::quantile(&errors, 0.9),
        errors.iter().copied().fold(0.0, f64::max),
        reg.seconds
    );
    Some((errors, um))
}

fn check(region: &str, fixed: &str, moving: &str, method: Method, median_um: f64, p90_um: f64) {
    let Some((e, _)) = run(region, fixed, moving, method) else {
        eprintln!("Orion registration pairs not found; skipping (set PATINA_REGISTRATION_DATA)");
        return;
    };
    assert!(fit::median(&e) < median_um, "median {} um", fit::median(&e));
    assert!(
        fit::quantile(&e, 0.9) < p90_um,
        "p90 {} um",
        fit::quantile(&e, 0.9)
    );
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
