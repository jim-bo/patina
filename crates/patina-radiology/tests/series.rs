//! Scan, sort and decode a synthetic CT series written as real DICOM files.

use patina_radiology::testing::{Phantom, phantom_hu, write_contours, write_mask, write_phantom};
use patina_radiology::{Window, decode_slice, find, is_radiology, presets, render, scan};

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
        assert_eq!(std::path::PathBuf::from(&slice.key), paths[k], "slice {k}");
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
fn a_pixel_size_is_given_or_none() {
    for (given, want) in [
        (Some(0.8), Some([0.8, 0.8])),
        (None, None),
        (Some(0.0), None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let p = Phantom {
            pixel_mm: given,
            ..Phantom::default()
        };
        write_phantom(dir.path(), &p).unwrap();
        let s = scan(dir.path()).unwrap().remove(0);
        assert_eq!(s.pixel_spacing, want);
        assert_eq!(s.pixel_aspect(), 1.0);
    }
}

#[test]
fn slices_without_positions_have_no_location() {
    let dir = tempfile::tempdir().unwrap();
    let p = Phantom {
        positions: false,
        ..Phantom::default()
    };
    write_phantom(dir.path(), &p).unwrap();
    let s = scan(dir.path()).unwrap().remove(0);
    assert!(
        s.slices
            .iter()
            .all(|x| x.position.is_none() && x.location.is_none())
    );
    assert_eq!(s.slice_spacing, None);
    let numbers: Vec<_> = s.slices.iter().map(|x| x.instance_number).collect();
    assert_eq!(numbers, (1..=12).map(Some).collect::<Vec<_>>());

    // One slice that lacks it: the others still say where they are.
    let all = Phantom::default();
    let whole = tempfile::tempdir().unwrap();
    let paths = write_phantom(whole.path(), &all).unwrap();
    std::fs::copy(dir.path().join(paths[3].file_name().unwrap()), &paths[3]).unwrap();
    let s = scan(whole.path()).unwrap().remove(0);
    assert_eq!(s.slice_spacing, None);
    let numbers: Vec<_> = s.slices.iter().map(|x| x.instance_number).collect();
    assert_eq!(numbers, (1..=12).map(Some).collect::<Vec<_>>());
    assert_eq!(s.slices.iter().filter(|x| x.location.is_none()).count(), 1);
    assert_eq!(s.slices[0].location, Some(27.5));
}

#[test]
fn slices_that_dont_say_which_way_they_face_have_no_plane_or_location() {
    let dir = tempfile::tempdir().unwrap();
    let p = Phantom {
        oriented: false,
        ..Phantom::default()
    };
    write_phantom(dir.path(), &p).unwrap();
    let s = scan(dir.path()).unwrap().remove(0);
    assert_eq!((s.plane(), s.orientation), (None, None));
    assert!(s.slices.iter().all(|x| x.position.is_some()));
    assert!(s.slices.iter().all(|x| x.location.is_none()));
    assert_eq!(s.slice_spacing, None);
    let numbers: Vec<_> = s.slices.iter().map(|x| x.instance_number).collect();
    assert_eq!(numbers, (1..=12).map(Some).collect::<Vec<_>>());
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
fn outlines_among_the_files_are_found_apart_from_the_series() {
    let dir = tempfile::tempdir().unwrap();
    let p = Phantom::default();
    // Named so that a mask is the first file of the folder.
    let (mask, contours) = (dir.path().join("a.dcm"), dir.path().join("b.dcm"));
    write_mask(&mask, &p, "MANUAL").unwrap();
    write_contours(&contours, &p).unwrap();
    assert!(!is_radiology(dir.path()), "outlines alone are no scan");
    let slices = write_phantom(&dir.path().join("ct"), &p).unwrap();
    assert!(is_radiology(dir.path()));
    let all = find(dir.path()).unwrap();
    assert_eq!(all.series.len(), 1);
    assert_eq!(all.series[0].slices.len(), p.slices);
    let keys: Vec<_> = all.outlines.iter().map(|o| o.key.as_str()).collect();
    assert_eq!(keys, [mask.to_str().unwrap(), contours.to_str().unwrap()]);
    // One file brings what lies beside it, not the folders above.
    assert!(find(&slices[0]).unwrap().outlines.is_empty());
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
    assert_eq!(one[0].plane(), Some("sagittal"));
}

/// JPEG-LS slices, which DICOM-rs's Rust codecs do not read, open like any
/// other (12-bit JPEG takes the same path; see patina-dicom-codecs).
#[test]
fn jpeg_ls_slices_decode_to_the_same_hu() {
    use dicom_core::value::PixelFragmentSequence;
    use dicom_core::{DataElement, VR};
    use dicom_dictionary_std::{tags, uids};

    let dir = tempfile::tempdir().unwrap();
    let p = Phantom::default();
    let paths = write_phantom(dir.path(), &p).unwrap();
    let before = decode_slice(&scan(dir.path()).unwrap()[0], 3).unwrap();

    let mut obj = dicom_object::open_file(&paths[3]).unwrap();
    let raw = obj.element(tags::PIXEL_DATA).unwrap().to_bytes().unwrap();
    let samples: Vec<u16> = raw
        .chunks(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    let jls = j2k_jpegls::encode_jpegls(
        j2k_jpegls::JpegLsSamples::U16 {
            data: &samples,
            width: p.size,
            height: p.size,
            components: 1,
        },
        &j2k_jpegls::JpegLsEncodeOptions::new(16),
    )
    .unwrap();
    obj.put(DataElement::new(
        tags::PIXEL_DATA,
        VR::OB,
        PixelFragmentSequence::new(vec![], vec![jls.data]),
    ));
    obj.update_meta(|m| m.transfer_syntax = uids::JPEGLS_LOSSLESS.into());
    obj.write_to_file(&paths[3]).unwrap();

    let after = decode_slice(&scan(dir.path()).unwrap()[0], 3).unwrap();
    for (x, y) in (0..p.size).flat_map(|y| (0..p.size).map(move |x| (x, y))) {
        assert_eq!(after.get(x, y), before.get(x, y), "at {x},{y}");
    }
}

/// What is said of a phantom of 12 slices, 2.5 mm apart, without those in
/// `lost`.
fn note_without(lost: &[usize]) -> Option<String> {
    let dir = tempfile::tempdir().unwrap();
    let paths = write_phantom(dir.path(), &Phantom::default()).unwrap();
    for k in lost {
        std::fs::remove_file(&paths[*k]).unwrap();
    }
    scan(dir.path()).unwrap()[0].spacing_note()
}

#[test]
fn a_missing_slice_is_named() {
    assert_eq!(note_without(&[]), None);
    assert_eq!(
        note_without(&[0, 11]),
        None,
        "nothing shows that an end is missing"
    );
    assert_eq!(
        note_without(&[5]).unwrap(),
        "Slices 5 and 6 are 5 mm apart, the others 2.5 mm. A slice may be missing."
    );
    assert_eq!(
        note_without(&[3, 7, 8]).unwrap(),
        "Slices 3 and 4 (5 mm), 6 and 7 (7.5 mm) are further apart than the others (2.5 mm). \
         Slices may be missing."
    );
}
