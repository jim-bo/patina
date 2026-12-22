//! The same scenario against Patina's native store and an Orthanc server,
//! comparing every answer. Orthanc is the reference: a difference is a bug
//! in ours or a written-down exception below.
//!
//! Runs when `PATINA_TEST_ORTHANC` names an Orthanc server with the
//! DICOMweb plugin, such as `http://localhost:8042` (CI starts one; see
//! docs/dicom-server.md). It stores and deletes only the phantom study.
//!
//! Known, accepted differences:
//! - Orthanc's QIDO answers have no file size or checksum, and leave out
//!   Available Transfer Syntax UID unless asked in its configuration, so
//!   those are left out of the comparison.
//! - Orthanc keeps the first copy when an instance is sent again with other
//!   bytes; the native store keeps the new one. Not exercised here.

use patina_dicom_store::{DicomStore, Error, Instance, NativeStore, OrthancStore, Outcome};
use patina_radiology::testing::{Phantom, write_phantom};

fn orthanc() -> Option<OrthancStore> {
    let url = std::env::var("PATINA_TEST_ORTHANC").ok()?;
    let s = OrthancStore::new(&url);
    match (
        std::env::var("PATINA_TEST_ORTHANC_USER"),
        std::env::var("PATINA_TEST_ORTHANC_PASSWORD"),
    ) {
        (Ok(u), Ok(p)) => Some(s.with_basic_auth(&u, &p)),
        _ => Some(s),
    }
}

fn without_file_facts(mut v: Vec<Instance>) -> Vec<Instance> {
    for i in &mut v {
        i.size = 0;
        i.sha256.clear();
        i.transfer_syntax_uid.clear();
    }
    v
}

const STUDY: &str = "1.2.826.0.1.3680043.10.1234";

#[test]
fn native_store_answers_as_orthanc_does() {
    let Some(reference) = orthanc() else {
        eprintln!("PATINA_TEST_ORTHANC is not set; skipping the Orthanc comparison");
        return;
    };
    let src = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let native = NativeStore::open(root.path()).unwrap();
    let a = Phantom {
        slices: 6,
        ..Phantom::default()
    };
    let b = Phantom {
        slices: 3,
        series_uid: "1.2.826.0.1.3680043.10.1234.2".into(),
        description: "Bone".into(),
        series_number: 2,
        ..Phantom::default()
    };
    let mut files = Vec::new();
    for (dir, p) in [("a", &a), ("b", &b)] {
        for f in write_phantom(&src.path().join(dir), p).unwrap() {
            files.push(std::fs::read(f).unwrap());
        }
    }
    match reference.delete_study(STUDY) {
        Ok(_) | Err(Error::NotFound(_)) => {}
        Err(e) => panic!("cleaning Orthanc: {e}"),
    }
    let stores: [(&str, &dyn DicomStore); 2] = [("native", &native), ("orthanc", &reference)];

    for (name, s) in stores {
        for f in &files {
            assert_eq!(s.store(f).unwrap().outcome, Outcome::Stored, "{name}");
        }
        assert_eq!(
            s.store(&files[0]).unwrap().outcome,
            Outcome::Unchanged,
            "{name}: same bytes again"
        );
    }

    let study = |s: &dyn DicomStore| s.study(STUDY).unwrap();
    assert_eq!(study(&native), study(&reference), "study row");
    assert_eq!(
        native.series(STUDY).unwrap(),
        reference.series(STUDY).unwrap(),
        "series rows"
    );
    for p in [&a, &b] {
        let n = without_file_facts(native.instances(&p.series_uid).unwrap());
        let o = without_file_facts(reference.instances(&p.series_uid).unwrap());
        assert_eq!(n, o, "instances of {}", p.series_uid);
        let sop = &n[0].sop_instance_uid;
        assert_eq!(
            without_file_facts(vec![native.instance(sop).unwrap()]),
            without_file_facts(vec![reference.instance(sop).unwrap()])
        );
        assert_eq!(
            native.retrieve(sop).unwrap(),
            reference.retrieve(sop).unwrap(),
            "file bytes"
        );
    }

    for (name, s) in stores {
        assert_eq!(s.delete_series(&b.series_uid).unwrap(), 3, "{name}");
        assert!(
            matches!(s.instances(&b.series_uid), Err(Error::NotFound(_))),
            "{name}"
        );
    }
    assert_eq!(
        study(&native),
        study(&reference),
        "study after deleting a series"
    );
    for (name, s) in stores {
        assert_eq!(s.delete_study(STUDY).unwrap(), 6, "{name}");
        assert!(matches!(s.study(STUDY), Err(Error::NotFound(_))), "{name}");
    }
}
