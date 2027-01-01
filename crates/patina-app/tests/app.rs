//! The app's integration tests, as one program. Each file here used to be a
//! test program of its own, and linking the whole desktop app 49 times was
//! most of what CI and local runs spent compiling. Run one file's tests with,
//! for example, `cargo test -p patina-app --test app analysis::`.
//!
//! A test that needs a process to itself (its own GPU device via
//! `run_headless`, or process-wide account / endpoint overrides) goes in a
//! file listed as its own `[[test]]` in Cargo.toml instead.

mod common;

#[path = "agents.rs"]
mod agents;
#[path = "analysis.rs"]
mod analysis;
#[path = "anatomy.rs"]
mod anatomy;
#[path = "annotations.rs"]
mod annotations;
#[path = "behaviour.rs"]
mod behaviour;
#[path = "catalog.rs"]
mod catalog;
#[path = "cell_sets.rs"]
mod cell_sets;
#[path = "clean_names.rs"]
mod clean_names;
#[path = "clusters.rs"]
mod clusters;
#[path = "compare.rs"]
mod compare;
#[path = "cyclic_debris.rs"]
mod cyclic_debris;
#[path = "explore.rs"]
mod explore;
#[path = "figure.rs"]
mod figure;
#[path = "guides.rs"]
mod guides;
#[path = "he_tumour.rs"]
mod he_tumour;
#[path = "local_qc.rs"]
mod local_qc;
#[path = "local_server.rs"]
mod local_server;
#[path = "mac.rs"]
mod mac;
#[path = "menus.rs"]
mod menus;
#[path = "mif_immunoprofile.rs"]
mod mif_immunoprofile;
#[path = "multiplex.rs"]
mod multiplex;
#[path = "nav.rs"]
mod nav;
#[path = "notes.rs"]
mod notes;
#[path = "outside_methods.rs"]
mod outside_methods;
#[path = "phi.rs"]
mod phi;
#[path = "phi_sheet.rs"]
mod phi_sheet;
#[path = "pixel_classifier.rs"]
mod pixel_classifier;
#[path = "predictions.rs"]
mod predictions;
#[path = "projects.rs"]
mod projects;
#[path = "real_workflows.rs"]
mod real_workflows;
#[path = "relay.rs"]
mod relay;
#[path = "review.rs"]
mod review;
#[path = "review_mode.rs"]
mod review_mode;
#[path = "second_check.rs"]
mod second_check;
#[path = "series.rs"]
mod series;
#[path = "servers.rs"]
mod servers;
#[path = "slide_qc.rs"]
mod slide_qc;
#[path = "spatial.rs"]
mod spatial;
#[path = "studies.rs"]
mod studies;
#[path = "tissue_teach.rs"]
mod tissue_teach;
#[path = "trident.rs"]
mod trident;
#[path = "ui.rs"]
mod ui;
#[path = "visium_hd.rs"]
mod visium_hd;
#[path = "work.rs"]
mod work;
#[path = "workflows.rs"]
mod workflows;
#[path = "xenium.rs"]
mod xenium;

/// With `autotests = false`, a file nobody lists would silently never run.
#[test]
fn every_test_file_is_listed() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let listed = include_str!("app.rs").to_owned() + include_str!("../Cargo.toml");
    for f in std::fs::read_dir(root.join("tests")).unwrap() {
        let name = f.unwrap().file_name().into_string().unwrap();
        if name.ends_with(".rs") {
            assert!(
                listed.contains(&format!("\"{name}\""))
                    || listed.contains(&format!("\"tests/{name}\"")),
                "tests/{name} is in neither tests/app.rs nor Cargo.toml, so it never runs"
            );
        }
    }
}
