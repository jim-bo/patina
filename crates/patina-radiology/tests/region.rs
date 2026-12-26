//! An outline cut out of its scan, to be measured.

use patina_radiology::testing::{Phantom, phantom_hu, write_contours, write_mask, write_phantom};
use patina_radiology::{Contours, Segmentation, Series, decode_slice, scan};

fn phantom(p: &Phantom) -> (tempfile::TempDir, Series) {
    let dir = tempfile::tempdir().unwrap();
    write_phantom(dir.path(), p).unwrap();
    let series = scan(dir.path()).unwrap().remove(0);
    (dir, series)
}

fn mask(p: &Phantom) -> patina_radiology::seg::Placed {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mask.dcm");
    write_mask(&path, p, "MANUAL").unwrap();
    let (_scan, series) = phantom(p);
    let seg = Segmentation::read(&std::fs::read(path).unwrap()).unwrap();
    seg.place(&series).unwrap()
}

#[test]
fn a_mask_holds_exactly_the_scans_own_values() {
    // The mask's rows are stored back to front, so this fails if either is
    // read the wrong way round.
    let p = Phantom::default();
    let (_dir, series) = phantom(&p);
    let r = mask(&p)
        .region(&series, 2, 4.0, |k| decode_slice(&series, k))
        .unwrap();
    assert_eq!(r.spacing, [0.8, 0.8, 2.5]);
    assert_eq!(r.size[2], p.slices);
    let mut rod = 0;
    for k in 0..p.slices {
        for y in 0..p.size {
            rod += (0..p.size)
                .filter(|x| phantom_hu(&p, k, *x, y) == 1000)
                .count();
        }
    }
    assert_eq!(r.count(), rod);
    assert!(r.inside_values().all(|v| v == 1000.0));
    // And there is scan around it, for the filters.
    assert!(r.values.contains(&0.0));
}

#[test]
fn contours_are_filled() {
    let p = Phantom {
        size: 256,
        slices: 4,
        ..Phantom::default()
    };
    let (dir, series) = phantom(&p);
    let path = dir.path().join("contours.dcm");
    write_contours(&path, &p).unwrap();
    let c = Contours::read(&std::fs::read(path).unwrap()).unwrap();
    let placed = c.place(&series).unwrap();
    let structure = placed.structures().iter().find(|s| s.name == "Box");
    let r = placed
        .region(&series, structure.unwrap().number, 0.0, |k| {
            decode_slice(&series, k)
        })
        .unwrap();
    // 20 mm in pixels of 0.8 mm, on every slice.
    assert_eq!(r.count(), 25 * 25 * p.slices);
}

#[test]
fn a_missing_slice_is_refused() {
    let p = Phantom::default();
    let (_dir, mut series) = phantom(&p);
    let placed = mask(&p);
    assert_eq!(placed.slices_skipped(2), 0);
    series.slices.remove(5);
    let why = placed
        .region(&series, 2, 4.0, |k| decode_slice(&series, k))
        .unwrap_err()
        .to_string();
    assert!(why.contains("5.0 mm apart"), "{why}");
}
