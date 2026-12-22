//! Scan, sort and decode a synthetic CT series written as real DICOM files.

use patina_radiology::testing::{Phantom, phantom_hu, write_phantom};
use patina_radiology::{Window, decode_slice, is_radiology, presets, render, scan};

#[test]
fn slices_sort_by_position_and_decode_to_hu() {
    let dir = tempfile::tempdir().unwrap();
    let p = Phantom::default();
    let paths = write_phantom(dir.path(), &p).unwrap();
    assert!(is_radiology(dir.path()));
    assert!(is_radiology(&paths[0]));

    let series = scan(dir.path()).unwrap();
    assert_eq!(series.len(), 1);
    let s = &series[0];
    assert_eq!(s.modality, "CT");
    assert_eq!(s.slices.len(), p.slices);
    assert_eq!(s.skipped, 0);
    assert_eq!((s.rows, s.cols), (p.size, p.size));
    assert!((s.slice_spacing.unwrap() - p.spacing_mm).abs() < 1e-9);
    assert_eq!(s.default_window(), Some(Window::new(400.0, 40.0)));
    // Sorted by z, not by file name or (reversed) instance number.
    for (k, slice) in s.slices.iter().enumerate() {
        assert_eq!(slice.path, paths[k], "slice {k}");
    }
    for k in [0, p.slices / 2, p.slices - 1] {
        let plane = decode_slice(s, k).unwrap();
        for (x, y) in [(0, 0), (p.size / 2, p.size / 2), (p.size / 4, p.size / 2)] {
            assert_eq!(
                plane.get(x, y),
                Some(f32::from(phantom_hu(&p, k, x, y))),
                "slice {k} at {x},{y}"
            );
        }
        let grey = render(&plane, presets("CT")[0].1, false);
        assert_eq!(grey.len(), (p.size * p.size) as usize);
        assert_eq!(grey[0], 0, "air is black in a soft-tissue window");
    }
}

#[test]
fn a_file_opens_its_own_series_first() {
    let dir = tempfile::tempdir().unwrap();
    let a = Phantom {
        slices: 8,
        ..Phantom::default()
    };
    let b = Phantom {
        slices: 4,
        series_uid: "1.2.826.0.1.3680043.10.1234.2".into(),
        description: "Second".into(),
        ..Phantom::default()
    };
    write_phantom(&dir.path().join("a"), &a).unwrap();
    let b_paths = write_phantom(&dir.path().join("b"), &b).unwrap();
    let both = scan(dir.path()).unwrap();
    assert_eq!(both.len(), 2);
    assert_eq!(both[0].slices.len(), 8, "largest first");
    let one = scan(&b_paths[0]).unwrap();
    assert_eq!(one[0].description, "Second");
}

#[test]
fn non_dicom_folders_are_not_radiology() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("notes.txt"), "hello").unwrap();
    assert!(!is_radiology(dir.path()));
    assert!(scan(dir.path()).is_err());
}

/// Reformats of one scan often share a series UID: each orientation is a
/// stack to choose, and a scout or two is counted, not hidden silently.
#[test]
fn orientations_of_one_series_are_separate_stacks() {
    let dir = tempfile::tempdir().unwrap();
    let axial = Phantom::default();
    let sagittal = Phantom {
        slices: 5,
        sagittal: true,
        ..Phantom::default()
    };
    let scouts = Phantom {
        slices: 2,
        size: 32,
        ..Phantom::default()
    };
    write_phantom(&dir.path().join("a"), &axial).unwrap();
    let sag = write_phantom(&dir.path().join("b"), &sagittal).unwrap();
    write_phantom(&dir.path().join("c"), &scouts).unwrap();
    let s = scan(dir.path()).unwrap();
    let got: Vec<_> = s
        .iter()
        .map(|s| (s.label(), s.slices.len(), s.skipped))
        .collect();
    assert_eq!(
        got,
        [
            ("CT Phantom, axial, 12 slices".to_owned(), 12, 2),
            ("CT Phantom, sagittal, 5 slices".to_owned(), 5, 0),
        ]
    );
    // Opening one file of the smaller stack shows that stack.
    std::fs::copy(&sag[0], dir.path().join("a/sag.dcm")).unwrap();
    for (k, p) in sag.iter().enumerate().skip(1) {
        std::fs::copy(p, dir.path().join(format!("a/sag{k}.dcm"))).unwrap();
    }
    let one = scan(&dir.path().join("a/sag.dcm")).unwrap();
    assert_eq!(one[0].plane(), "sagittal");
}
