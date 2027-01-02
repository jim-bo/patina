//! A series goes to the engine the way the networks expect it, whichever way
//! its slices run, and outlines come back on the same pixels.

use patina_anatomy::scan::Layout;
use patina_radiology::testing::{Phantom, phantom_hu, write_phantom};
use patina_radiology::{DiskSource, Series, scan};

fn read(p: &Phantom) -> (Series, DiskSource, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    write_phantom(dir.path(), p).unwrap();
    let series = scan(dir.path()).unwrap().remove(0);
    let source = DiskSource {
        path: dir.path().to_path_buf(),
    };
    (series, source, dir)
}

#[test]
fn axial_slices_are_turned() {
    let p = Phantom {
        slices: 5,
        size: 16,
        ..Phantom::default()
    };
    let (series, source, _dir) = read(&p);
    let layout = Layout::of(&series).unwrap();
    assert_eq!(layout.size, [5, 16, 16]);
    assert_eq!(layout.spacing, [2.5, 0.8, 0.8]);
    let volume = layout.read(&series, &source, &|_| {}).unwrap();
    // DICOM's rows go to the back and its columns to the left; here they go
    // to the front and to the right.
    for (k, y, x) in [(0, 0, 0), (1, 7, 11), (4, 8, 5), (2, 7, 7)] {
        let want = phantom_hu(&p, k, 15 - x as u32, 15 - y as u32);
        let got = volume.values[(k * 16 + y) * 16 + x];
        assert_eq!(got, f32::from(want), "{k} {y} {x}");
    }
}

#[test]
fn sagittal_slices_are_turned() {
    // Rows from the head down, columns from the
    // front to the back.
    let p = Phantom {
        slices: 6,
        size: 16,
        sagittal: true,
        ..Phantom::default()
    };
    let (series, source, _dir) = read(&p);
    let layout = Layout::of(&series).unwrap();
    assert_eq!(layout.size, [16, 16, 6]);
    assert_eq!(layout.spacing, [0.8, 0.8, 2.5]);
    let volume = layout.read(&series, &source, &|_| {}).unwrap();
    for up in 0..16 {
        for front in 0..16 {
            for right in 0..6 {
                // The phantom's slices go to the left.
                let want = phantom_hu(&p, 5 - right, 15 - front as u32, 15 - up as u32);
                let got = volume.values[(up * 16 + front) * 6 + right];
                assert_eq!(got, f32::from(want), "{up} {front} {right}");
            }
        }
    }
}

#[test]
fn outlines_come_back_on_their_pixels() {
    for sagittal in [false, true] {
        let p = Phantom {
            slices: 7,
            size: 12,
            sagittal,
            ..Phantom::default()
        };
        let (series, source, _dir) = read(&p);
        let layout = Layout::of(&series).unwrap();
        let volume = layout.read(&series, &source, &|_| {}).unwrap();
        let bone: Vec<u8> = volume.values.iter().map(|v| u8::from(*v > 500.0)).collect();
        let back = layout.back(&bone);
        for (k, slice) in series.slices.iter().enumerate() {
            // The phantom's own number of the slice, from where it sits.
            let at = slice.position.unwrap()[if sagittal { 0 } else { 2 }];
            let own = (at / p.spacing_mm).round() as usize;
            for i in 0..144u32 {
                let want = phantom_hu(&p, own, i % 12, i / 12) == 1000;
                assert_eq!(
                    back[k * 144 + i as usize] == 1,
                    want,
                    "slice {k}, pixel {i}"
                );
            }
        }
    }
}

#[test]
fn a_missing_slice_is_refused() {
    let p = Phantom::default();
    let dir = tempfile::tempdir().unwrap();
    let files = write_phantom(dir.path(), &p).unwrap();
    std::fs::remove_file(&files[6]).unwrap();
    let series = scan(dir.path()).unwrap().remove(0);
    let e = Layout::of(&series).unwrap_err();
    assert!(e.contains("slices 6 and 7 are 5.00 mm apart"), "{e}");
}

#[test]
fn a_series_that_is_nowhere_is_refused() {
    let p = Phantom {
        positions: false,
        ..Phantom::default()
    };
    let (series, _source, _dir) = read(&p);
    let e = Layout::of(&series).unwrap_err();
    assert!(e.contains("don't say where the slices are"), "{e}");
}

#[test]
fn a_pixel_has_one_place_and_comes_back_from_it() {
    for sagittal in [false, true] {
        let p = Phantom {
            slices: 9,
            size: 16,
            sagittal,
            ..Phantom::default()
        };
        let (series, source, _dir) = read(&p);
        let layout = Layout::of(&series).unwrap();
        let volume = layout.read(&series, &source, &|_| {}).unwrap();
        for (k, y, x) in [(0, 0, 0), (1, 7, 11), (8, 15, 5), (4, 8, 6)] {
            let (row, col) = (f64::from(y) + 0.5, f64::from(x) + 0.5);
            let mm = layout.place(k, row, col);
            let at: [usize; 3] = std::array::from_fn(|i| (mm[i] / volume.spacing[i]) as usize);
            let i = (at[0] * volume.size[1] + at[1]) * volume.size[2] + at[2];
            assert_eq!(volume.values[i], f32::from(phantom_hu(&p, k, x, y)));
            let (slice, r, c) = layout.on_slice(mm).unwrap();
            assert_eq!(slice, k);
            assert!((r - row).abs() < 1e-6 && (c - col).abs() < 1e-6);
        }
        assert_eq!(layout.on_slice([1e4, 1.0, 1.0]), None);
        assert_eq!(layout.on_slice([-0.1, 1.0, 1.0]), None);
    }
}
