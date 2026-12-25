//! Published masks on their scan: placed by where they sit in the patient,
//! and refused where they don't belong.

use patina_radiology::seg::{Loop, Placed};
use patina_radiology::testing::{Phantom, phantom_hu, write_mask, write_phantom};
use patina_radiology::{Segmentation, scan};

fn placed(scan_of: &Phantom, mask_of: &Phantom) -> Result<Placed, String> {
    let dir = tempfile::tempdir().unwrap();
    write_phantom(&dir.path().join("ct"), scan_of).unwrap();
    let file = dir.path().join("mask.dcm");
    write_mask(&file, mask_of, "MANUAL").unwrap();
    let series = scan(&dir.path().join("ct")).unwrap().remove(0);
    Segmentation::read(&std::fs::read(file).unwrap())
        .and_then(|s| s.place(&series))
        .map_err(|e| e.to_string())
}

/// Whether a point is inside the edges: holes are edges too.
fn inside(loops: &[Loop], [x, y]: [f64; 2]) -> bool {
    let mut on = false;
    for l in loops {
        for i in 0..l.len() {
            let (a, b) = (l[i], l[(i + 1) % l.len()]);
            if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
                on = !on;
            }
        }
    }
    on
}

#[test]
fn a_mask_stored_back_to_front_lands_on_its_pixels() {
    // An odd size, so frames start in the middle of a byte.
    let p = Phantom {
        size: 45,
        ..Phantom::default()
    };
    let m = placed(&p, &p).unwrap();
    let names: Vec<_> = m.structures().iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Body", "Rod"]);
    assert_eq!(m.structures()[0].made, "MANUAL");
    assert_eq!(m.unplaced, 0);
    for (number, least) in [(1, 0), (2, 1000)] {
        assert_eq!(m.slices(number).count(), p.slices);
        for k in 0..p.slices {
            let loops = m.outlines(k, number);
            for y in 0..p.size {
                for x in 0..p.size {
                    assert_eq!(
                        inside(&loops, [f64::from(x) + 0.5, f64::from(y) + 0.5]),
                        phantom_hu(&p, k, x, y) >= least,
                        "structure {number}, slice {k}, pixel {x}, {y}"
                    );
                }
            }
        }
    }
    assert!(m.outlines(0, 3).is_empty());
}

#[test]
fn a_mask_goes_only_on_the_scan_it_was_drawn_on() {
    let p = Phantom::default();
    let other = Phantom {
        series_uid: "1.2.826.0.1.3680043.10.1234.2".into(),
        ..Phantom::default()
    };
    let e = placed(&other, &p).unwrap_err();
    assert!(e.contains("another scan"), "{e}");
    let sagittal = Phantom {
        sagittal: true,
        ..Phantom::default()
    };
    let e = placed(&sagittal, &p).unwrap_err();
    assert!(e.contains("another way"), "{e}");
    let unmeasured = Phantom {
        pixel_mm: None,
        ..Phantom::default()
    };
    let e = placed(&unmeasured, &p).unwrap_err();
    assert!(e.contains("no pixel size"), "{e}");
    // A scan that doesn't say where its slices are.
    let unplaced = Phantom {
        positions: false,
        ..Phantom::default()
    };
    let e = placed(&unplaced, &p).unwrap_err();
    assert!(e.contains("where its slices are"), "{e}");
    // Or which way they face.
    let unturned = Phantom {
        oriented: false,
        ..Phantom::default()
    };
    let e = placed(&unturned, &p).unwrap_err();
    assert!(e.contains("which way its slices face"), "{e}");
}

#[test]
fn slices_the_scan_lacks_are_counted() {
    let p = Phantom::default();
    let short = Phantom {
        slices: 10,
        ..Phantom::default()
    };
    // The same scan, two slices of the mask beyond its end.
    let m = placed(&short, &p).unwrap();
    assert_eq!((m.unplaced, m.slices(1).count()), (4, 10));
}

#[test]
fn what_is_not_a_mask_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let files = write_phantom(dir.path(), &Phantom::default()).unwrap();
    let e = Segmentation::read(&std::fs::read(&files[0]).unwrap()).unwrap_err();
    assert!(e.to_string().contains("not a DICOM Segmentation"), "{e}");
    assert!(Segmentation::read(b"nothing").is_err());
}
