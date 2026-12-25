//! Published radiotherapy contours on their scan: placed by where they lie in
//! the patient, and refused where they don't belong.

use patina_radiology::seg::Placed;
use patina_radiology::testing::{Phantom, write_contours, write_mask, write_phantom};
use patina_radiology::{Published, scan};

fn placed(scan_of: &Phantom, drawn_on: &Phantom) -> Result<Placed, String> {
    let dir = tempfile::tempdir().unwrap();
    write_phantom(&dir.path().join("ct"), scan_of).unwrap();
    let file = dir.path().join("contours.dcm");
    write_contours(&file, drawn_on).unwrap();
    let series = scan(&dir.path().join("ct")).unwrap().remove(0);
    Published::read(&std::fs::read(file).unwrap())
        .and_then(|s| s.place(&series))
        .map_err(|e| e.to_string())
}

#[test]
fn contours_land_where_they_lie_in_the_patient() {
    let p = Phantom::default();
    let c = placed(&p, &p).unwrap();
    assert_eq!(c.description(), "Phantom contours");
    let names: Vec<_> = c
        .structures()
        .iter()
        .map(|s| (s.number, s.name.as_str(), s.made.as_str()))
        .collect();
    // One that was never drawn is not listed.
    assert_eq!(names, [(1, "Box", "MANUAL"), (2, "Mark", "MANUAL")]);
    assert_eq!((c.unplaced, c.slices(1).count()), (0, p.slices));
    // The first pixel's centre is at -100 mm, and pixels are 0.8 mm.
    let px = |mm: f64| (mm + 100.0) / 0.8 + 0.5;
    let (a, b) = (px(-10.0), px(10.0));
    for k in 0..p.slices {
        let l = c.outlines(k, 1);
        assert_eq!((l.len(), l[0].len()), (1, 4));
        for (got, want) in l[0].iter().zip([[a, a], [b, a], [b, b], [a, b]]) {
            assert!((got[0] - want[0]).abs() < 1e-6 && (got[1] - want[1]).abs() < 1e-6);
        }
    }
    assert_eq!(c.slices(2).collect::<Vec<_>>(), [3]);
    assert_eq!(c.best_slice(2), Some(3));
    assert_eq!(c.outlines(3, 2)[0].len(), 1);
}

#[test]
fn contours_go_only_on_the_scan_they_were_drawn_on() {
    let p = Phantom::default();
    let other = Phantom {
        series_uid: "1.2.826.0.1.3680043.10.1234.2".into(),
        ..Phantom::default()
    };
    let e = placed(&other, &p).unwrap_err();
    assert!(e.contains("another scan"), "{e}");
    // The same scan's number on slices that run another way.
    let sagittal = Phantom {
        sagittal: true,
        ..Phantom::default()
    };
    let e = placed(&sagittal, &p).map(|c| c.slices(1).count());
    assert!(!matches!(e, Ok(n) if n > 0), "{e:?}");
    // A scan that doesn't say how large its pixels are.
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
    // Two slices of the outlines beyond the scan's end.
    let short = Phantom {
        slices: p.slices - 2,
        ..Phantom::default()
    };
    assert_eq!(placed(&short, &p).unwrap().unplaced, 2);
}

#[test]
fn either_format_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let (p, file) = (Phantom::default(), dir.path().join("mask.dcm"));
    write_mask(&file, &p, "MANUAL").unwrap();
    let read = Published::read(&std::fs::read(&file).unwrap()).unwrap();
    assert!(matches!(read, Published::Mask(_)));
    assert_eq!(read.series(), p.series_uid);
    let scan = write_phantom(&dir.path().join("ct"), &p).unwrap();
    assert!(Published::read(&std::fs::read(&scan[0]).unwrap()).is_err());
}
