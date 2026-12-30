//! Store, find, retrieve and delete with the native archive, using phantom
//! CT series written as real DICOM files.

use patina_dicom_store::{DicomStore, Error, NativeStore, Outcome};
use patina_radiology::testing::{Phantom, write_phantom};

fn files(dir: &std::path::Path, p: &Phantom) -> Vec<Vec<u8>> {
    write_phantom(dir, p)
        .unwrap()
        .iter()
        .map(|f| std::fs::read(f).unwrap())
        .collect()
}

#[test]
fn store_find_retrieve_delete() {
    let src = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let a = Phantom {
        slices: 6,
        ..Phantom::default()
    };
    let b = Phantom {
        slices: 3,
        series_uid: "1.2.826.0.1.3680043.10.1234.2".into(),
        description: "Bone".into(),
        ..Phantom::default()
    };
    let fa = files(&src.path().join("a"), &a);
    let fb = files(&src.path().join("b"), &b);

    let store = NativeStore::open(root.path()).unwrap();
    for f in fa.iter().chain(&fb) {
        assert_eq!(store.store(f).unwrap().outcome, Outcome::Stored);
    }
    assert_eq!(store.store(&fa[0]).unwrap().outcome, Outcome::Unchanged);

    let studies = store.studies().unwrap();
    assert_eq!(studies.len(), 1);
    let st = &studies[0];
    assert_eq!((st.series, st.instances), (2, 9));
    assert_eq!(st.modalities, vec!["CT".to_owned()]);

    let series = store.series(&st.study_instance_uid).unwrap();
    assert_eq!(series.len(), 2);
    let sa = series
        .iter()
        .find(|s| s.series_instance_uid == a.series_uid)
        .unwrap();
    assert_eq!(sa.instances, 6);
    assert_eq!(sa.series_description, "Phantom");

    let inst = store.instances(&a.series_uid).unwrap();
    assert_eq!(inst.len(), 6);
    // Sorted by instance number (the phantom numbers slices backwards).
    let nums: Vec<i64> = inst.iter().map(|i| i.instance_number.unwrap()).collect();
    assert_eq!(nums, vec![1, 2, 3, 4, 5, 6]);
    let got = store.retrieve(&inst[0].sop_instance_uid).unwrap();
    assert!(fa.contains(&got), "retrieve returns the stored bytes");

    // Same UIDs, different bytes: the series is re-sent with a new description.
    let src2 = tempfile::tempdir().unwrap();
    let a2 = Phantom {
        description: "Phantom v2".into(),
        ..a.clone()
    };
    let fa2 = files(src2.path(), &a2);
    assert_eq!(store.store(&fa2[0]).unwrap().outcome, Outcome::Replaced);
    let sa = store
        .series(&st.study_instance_uid)
        .unwrap()
        .into_iter()
        .find(|s| s.series_instance_uid == a.series_uid)
        .unwrap();
    assert_eq!(sa.series_description, "Phantom v2");

    // The index survives reopening.
    drop(store);
    let store = NativeStore::open(root.path()).unwrap();
    assert_eq!(store.study(&st.study_instance_uid).unwrap().instances, 9);

    assert_eq!(store.delete_instance(&inst[0].sop_instance_uid).unwrap(), 1);
    assert!(matches!(
        store.retrieve(&inst[0].sop_instance_uid),
        Err(Error::NotFound(_))
    ));
    assert_eq!(store.delete_series(&b.series_uid).unwrap(), 3);
    assert_eq!(store.study(&st.study_instance_uid).unwrap().series, 1);
    assert_eq!(store.delete_study(&st.study_instance_uid).unwrap(), 5);
    assert!(store.studies().unwrap().is_empty());
    assert!(matches!(
        store.delete_study(&st.study_instance_uid),
        Err(Error::NotFound(_))
    ));
    // No files are left behind.
    let left: Vec<_> = std::fs::read_dir(root.path().join("studies"))
        .unwrap()
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// Issue 919: a mask written without its patient took the study's away.
#[test]
fn a_file_without_a_patient_leaves_the_study_its_own() {
    let src = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let store = NativeStore::open(root.path()).unwrap();
    let named = Phantom {
        slices: 2,
        ..Phantom::default()
    };
    let nameless = Phantom {
        slices: 1,
        series_uid: "1.2.826.0.1.3680043.10.1234.2".into(),
        nameless: true,
        ..Phantom::default()
    };
    // Whichever comes first, the study has what any of its files says.
    let mut files = files(&src.path().join("nameless"), &nameless);
    files.extend(self::files(&src.path().join("named"), &named));
    files.push(files[0].clone());
    *files[3].last_mut().unwrap() ^= 1;
    for f in &files {
        store.store(f).unwrap();
    }
    let st = store.studies().unwrap().remove(0);
    assert_eq!((st.series, st.instances), (2, 3));
    assert_eq!(st.patient_id, "PHANTOM-001");
    assert_eq!(st.patient_name, "Phantom^Test");
    assert_eq!(st.patient_birth_date, "19700101");
    assert_eq!(st.study_date, "20261221");
    assert_eq!(st.study_description, "Phantom study");
    let series = store.series(&st.study_instance_uid).unwrap();
    assert_eq!(series[0].modality, "CT");

    // The same files again with the patient taken out do clear the study.
    let bare = Phantom {
        nameless: true,
        ..named
    };
    for f in self::files(&src.path().join("bare"), &bare) {
        assert_eq!(store.store(&f).unwrap().outcome, Outcome::Replaced);
    }
    let st = store.studies().unwrap().remove(0);
    assert_eq!((st.series, st.instances), (2, 3));
    assert_eq!(st.patient_id, "");
    assert_eq!(st.patient_name, "");
}

#[test]
fn refuses_what_is_not_dicom() {
    let root = tempfile::tempdir().unwrap();
    let store = NativeStore::open(root.path()).unwrap();
    assert!(matches!(store.store(b"hello"), Err(Error::NotDicom(_))));
    let mut fake = vec![0u8; 128];
    fake.extend_from_slice(b"DICM");
    fake.extend_from_slice(&[0u8; 16]);
    assert!(store.store(&fake).is_err());
    assert!(store.studies().unwrap().is_empty());
}

/// A cut-off copy of a stored file is refused and the good copy stays:
/// cut inside Pixel Data, and cut exactly before it.
#[test]
fn a_cut_off_file_never_replaces_a_good_one() {
    let src = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let store = NativeStore::open(root.path()).unwrap();
    let good = files(
        src.path(),
        &Phantom {
            slices: 1,
            ..Phantom::default()
        },
    )
    .remove(0);
    let sop = store.store(&good).unwrap().instance.sop_instance_uid;
    let pixel_data_at = good
        .windows(4)
        .rposition(|w| w == [0xE0, 0x7F, 0x10, 0x00])
        .expect("a Pixel Data element");
    for cut in [good.len() - 100, pixel_data_at + 20, pixel_data_at] {
        let r = store.store(&good[..cut]);
        assert!(
            r.is_err(),
            "a file cut at {cut} of {} was stored",
            good.len()
        );
        assert_eq!(store.retrieve(&sop).unwrap(), good, "cut at {cut}");
    }
}
