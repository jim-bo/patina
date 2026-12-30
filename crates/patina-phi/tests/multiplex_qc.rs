//! The QC of multiplex slides, on a made-up slide with planted faults. How
//! the rules do on real slides is in `e2e/mxif-qc-benchmark`, whose
//! `parity.py` compares this code with the rules that were scored there.

use patina_core::multiplex_qc::{Settings, Strictness};
use patina_phi::{multiplex_qc::check, qc, synth};

fn on(slide: &dyn patina_core::TileSource, s: &Settings) -> patina_phi::multiplex_qc::Report {
    check(slide, s, &|_| true).unwrap()
}

#[test]
fn planted_faults_are_found_where_they_are() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("planted.ome.tif");
    synth::multiplex_qc_slide(&path, 1).unwrap();
    let slide = patina_slide::open(&path).unwrap();
    let all = Settings::default();
    let r = on(slide.as_ref(), &all);
    let s = &r.summary;
    // (column, row) of each fault's areas, counted from the tissue's corner.
    let places =
        |r: &patina_phi::multiplex_qc::Report, fault: &str| -> Vec<(i64, i64, Vec<String>)> {
            r.summary
                .sample
                .iter()
                .flat_map(|p| {
                    let at = |v: f64| (v / r.summary.side).round() as i64 - 1;
                    p.found
                        .iter()
                        .filter(|f| f.fault == fault)
                        .map(move |f| (at(p.x), at(p.y), f.markers.clone()))
                })
                .collect()
        };
    let cd3 = || vec!["CD3".to_owned()];
    assert_eq!(s.areas, 20, "{s:?}");
    assert_eq!(places(&r, "blur"), [(1, 1, vec![])], "{s:?}");
    assert_eq!(places(&r, "weak-stain"), [(3, 1, cd3())], "{s:?}");
    assert_eq!(places(&r, "specks"), [(3, 2, cd3())], "{s:?}");
    assert_eq!(s.flagged, 3, "{s:?}");
    // CD3 loses all three areas, PanCK only the one that is out of focus.
    assert_eq!((s.usable["CD3"], s.usable["PanCK"]), (17, 19), "{s:?}");
    assert_eq!(r.faults.len(), 3);
    // The same areas are picked each time.
    assert_eq!(on(slide.as_ref(), &all), r);

    // A lab that cares only about PanCK hears nothing of CD3.
    let ck = Settings {
        markers: vec!["PanCK".into()],
        ..Settings::default()
    };
    let r = on(slide.as_ref(), &ck);
    assert_eq!(r.summary.flagged, 1, "{:?}", r.summary);
    assert!(!r.summary.usable.contains_key("CD3"));
    assert_ne!(r.summary.made_with, s.made_with);
    // Stricter settings never find less.
    let strict = Settings {
        faults: Settings::default()
            .faults
            .into_keys()
            .map(|k| (k, Strictness::Strict))
            .collect(),
        ..Settings::default()
    };
    assert!(on(slide.as_ref(), &strict).summary.flagged >= s.flagged);

    // Under the names that people gave the channels, as the settings say them.
    let named = patina_core::Slide {
        uri: path.display().to_string(),
        channel_names: ["DAPI", "CD3e", "PanCK", "Autofluorescence"]
            .map(str::to_owned)
            .to_vec(),
        ..Default::default()
    };
    let cd3e = qc::Options {
        multiplex: Some(Settings {
            markers: vec!["CD3e".into()],
            ..Settings::default()
        }),
        ..Default::default()
    };
    let r = qc::check_slide(&named, &cd3e, &|_| true).unwrap();
    assert_eq!(r.multiplex.unwrap().summary.usable["CD3e"], 17);

    // Stopped half-way.
    assert_eq!(
        check(slide.as_ref(), &all, &|p| p < 0.5).unwrap_err(),
        "stopped"
    );
    // The ordinary slide QC says that it needs these settings.
    assert!(qc::check_path(&path, &Default::default()).is_err());
}

/// #894: tissue far out of focus has no fine texture, and was taken for glass.
#[test]
fn tissue_far_out_of_focus_is_flagged_not_left_out() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("far.ome.tif");
    synth::multiplex_far_slide(&path).unwrap();
    let slide = patina_slide::open(&path).unwrap();
    let r = on(slide.as_ref(), &Settings::default());
    let s = &r.summary;
    assert_eq!(s.areas, 20, "{s:?}");
    let at = |v: f64| (v / s.side).round() as i64 - 1;
    let mut blurred: Vec<(i64, i64)> = s
        .sample
        .iter()
        .filter(|p| p.found.iter().any(|f| f.fault == "blur"))
        .map(|p| (at(p.x), at(p.y)))
        .collect();
    blurred.sort_unstable();
    assert_eq!(blurred, [(0, 2), (0, 3), (1, 1), (1, 2), (1, 3)], "{s:?}");
}
