//! The server's tests, as one program. Each file here used to be a test
//! program of its own, and linking the whole server 25 times was most of
//! what CI spent compiling. Run one file's tests with, for example,
//! `cargo test -p patina-server --test all publish::`.
//!
//! A test that needs a process to itself (something process-wide, such as
//! the storage locations in use) goes in a file listed as its own `[[test]]`
//! in Cargo.toml instead.

#[path = "access_log.rs"]
mod access_log;
#[path = "agent_triage.rs"]
mod agent_triage;
#[path = "agents.rs"]
mod agents;
#[path = "analysis.rs"]
mod analysis;
#[path = "cloud_detection.rs"]
mod cloud_detection;
#[path = "copies.rs"]
mod copies;
#[path = "dicomweb.rs"]
mod dicomweb;
#[path = "figures.rs"]
mod figures;
#[path = "findings.rs"]
mod findings;
#[path = "here.rs"]
mod here;
#[path = "images.rs"]
mod images;
#[path = "local.rs"]
mod local;
#[path = "notes.rs"]
mod notes;
#[path = "openapi.rs"]
mod openapi;
#[path = "phi_mode.rs"]
mod phi_mode;
#[path = "public.rs"]
mod public;
#[path = "publish.rs"]
mod publish;
#[path = "reading.rs"]
mod reading;
#[path = "records.rs"]
mod records;
#[path = "review.rs"]
mod review;
#[path = "review_sheet.rs"]
mod review_sheet;
#[path = "roundtrip.rs"]
mod roundtrip;
#[path = "server.rs"]
mod server;
#[path = "shares.rs"]
mod shares;
#[path = "site.rs"]
mod site;
#[path = "sso.rs"]
mod sso;
#[path = "studies.rs"]
mod studies;
#[path = "training.rs"]
mod training;
#[path = "viewers.rs"]
mod viewers;
#[path = "web.rs"]
mod web;
#[path = "workflow_fixes.rs"]
mod workflow_fixes;
#[path = "workflows.rs"]
mod workflows;

/// With `autotests = false`, a file nobody lists would silently never run.
#[test]
fn every_test_file_is_listed() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let listed = include_str!("all.rs").to_owned() + include_str!("../Cargo.toml");
    for f in std::fs::read_dir(root.join("tests")).unwrap() {
        let name = f.unwrap().file_name().into_string().unwrap();
        if name.ends_with(".rs") {
            assert!(
                listed.contains(&format!("\"{name}\""))
                    || listed.contains(&format!("\"tests/{name}\"")),
                "tests/{name} is in neither tests/all.rs nor Cargo.toml, so it never runs"
            );
        }
    }
}
