//! Register two slides from the command line and print the result as JSON.
//!
//! ```sh
//! cargo run --release -p patina-register --example register -- \
//!     fixed.ome.tif moving.ome.tif [rigid|similarity|affine|non_rigid] [landmarks.csv]
//! ```
//!
//! With a landmarks CSV (`moving_x,moving_y,fixed_x,fixed_y`, level-0
//! pixels) it also reports the target registration error against them.

use patina_register::{Method, Options, register};
use patina_types::Vec2;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: register FIXED MOVING [METHOD] [LANDMARKS.csv]");
        std::process::exit(2);
    }
    // A file, or the address of a public slide (`s3://…`), read as it streams.
    let open = |at: &str| {
        if at.contains("://") {
            patina_slide::open_url(at)
        } else {
            patina_slide::open(at)
        }
    };
    let fixed = open(&args[0])?;
    let moving = open(&args[1])?;
    let method = args
        .get(2)
        .and_then(|m| Method::parse(m))
        .unwrap_or_default();
    let mut opts = Options {
        method,
        ..Options::default()
    };
    if let Ok(d) = std::env::var("PATINA_NR_DIM") {
        opts.non_rigid_dim = d.parse()?;
    }
    opts.refine = std::env::var("PATINA_NO_REFINE").is_err();
    let reg = register(fixed.as_ref(), moving.as_ref(), &opts)?;
    let mut out = serde_json::json!({
        "method": reg.method,
        "transform_kind": reg.transform.kind(),
        "linear": reg.transform.linear_part(),
        "matches": reg.matches,
        "inliers": reg.inliers,
        "status": reg.status,
        "error": reg.error,
        "error_p90": reg.error_p90,
        "error_before_warp": reg.error_before_warp,
        "resolution": reg.resolution,
        "places_checked": reg.check.sampled,
        "places_matched": reg.check.patches.len(),
        "places": reg.check.patches,
        "rigid_residual": reg.rigid_residual,
        "fit_residual": reg.fit_residual,
        "unit": reg.error_unit,
        "correlation_before": reg.correlation_before,
        "correlation_after": reg.correlation_after,
        "seconds": reg.seconds,
        "notes": reg.notes,
    });
    let um = fixed.info().microns_per_pixel.unwrap_or(1.0);
    if let Some(csv) = args.get(3) {
        let text = std::fs::read_to_string(csv)?;
        let mut errs = Vec::new();
        for line in text.lines().skip(1) {
            let v: Vec<f64> = line
                .split(',')
                .filter_map(|s| s.trim().parse().ok())
                .collect();
            if v.len() == 4 {
                let q = reg.transform.forward(Vec2::new(v[0], v[1]));
                errs.push((q.x - v[2]).hypot(q.y - v[3]) * um);
                if std::env::var("PATINA_DEBUG").is_ok() {
                    let p = reg
                        .transform
                        .inverse(Vec2::new(v[2], v[3]))
                        .unwrap_or(Vec2::new(0.0, 0.0));
                    let inv_err = (p.x - v[0]).hypot(p.y - v[1]) * um;
                    eprintln!(
                        "{:8.1} {:8.1} -> err {:.1} um, inverse err {:.1} um",
                        v[2],
                        v[3],
                        errs[errs.len() - 1],
                        inv_err
                    );
                }
            }
        }
        out["tre_um_median"] = patina_register::fit::median(&errs).into();
        out["tre_um_p90"] = patina_register::fit::quantile(&errs, 0.9).into();
        out["tre_um_max"] = errs.iter().copied().fold(0.0, f64::max).into();
    } else {
        // Same-section pair: the truth is the identity.
        let info = moving.info();
        let mut errs = Vec::new();
        for i in 1..10 {
            for j in 1..10 {
                let p = Vec2::new(
                    info.width() as f64 * i as f64 / 10.0,
                    info.height() as f64 * j as f64 / 10.0,
                );
                let q = reg.transform.forward(p);
                errs.push((q.x - p.x).hypot(q.y - p.y) * um);
                if std::env::var("PATINA_DEBUG").is_ok() {
                    eprintln!(
                        "{:8.1} {:8.1} -> err {:.1} um",
                        p.x,
                        p.y,
                        errs[errs.len() - 1]
                    );
                }
            }
        }
        out["identity_error_um_median"] = patina_register::fit::median(&errs).into();
        out["identity_error_um_max"] = errs.iter().copied().fold(0.0, f64::max).into();
    }
    if let Ok(path) = std::env::var("PATINA_SAVE_TRANSFORM") {
        std::fs::write(path, serde_json::to_string(&reg.transform)?)?;
    }
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}
