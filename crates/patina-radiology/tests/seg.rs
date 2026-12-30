//! Published masks on their scan: placed by where they sit in the patient,
//! and refused where they don't belong.

use patina_radiology::seg::{Loop, Placed};
use patina_radiology::testing::{Phantom, phantom_hu, write_mask, write_phantom};
use patina_radiology::{Published, Segmentation, scan};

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

/// A label map written here is read back as it was, on the slices it was
/// drawn on, under the names and the model it was given.
#[test]
fn a_new_label_map_reads_back() {
    use patina_radiology::label_map::{About, Concept, Label, label_map};
    let dir = tempfile::tempdir().unwrap();
    let phantom = Phantom::default();
    let files = write_phantom(dir.path(), &phantom).unwrap();
    let series = scan(dir.path()).unwrap().remove(0);
    let label = |number, name| Label {
        number,
        name,
        category: Concept("123037004", "Anatomical structure"),
        kind: Concept("64033007", "Kidney"),
        side: Some(Concept("7771000", "Left")),
        lies_in: None,
    };
    let about = About {
        description: "Anatomy",
        model: "A model",
        model_version: "1",
        version: "0",
        date: "20261226",
        time: "120000",
        series_uid: "2.25.1",
        instance_uid: "2.25.2",
    };
    let size = phantom.size;
    // Nothing on the first slice; a rod of 7 in a body of 3 on the others.
    let drawn: Vec<Vec<u8>> = (0..phantom.slices)
        .map(|k| {
            let at = |i: u32| match phantom_hu(&phantom, k, i % size, i / size) {
                1000 => 7,
                0 => 3,
                _ => 0,
            };
            (0..size * size).map(at).collect()
        })
        .collect();
    let bytes = label_map(
        &series,
        &std::fs::read(&files[4]).unwrap(),
        &about,
        &[label(3, "Body"), label(7, "Rod")],
        |k| (k > 0).then(|| &drawn[k][..]),
    )
    .unwrap();
    assert!(bytes.len() < 20_000, "{} bytes, not deflated", bytes.len());

    let seg = Segmentation::read(&bytes).unwrap();
    assert_eq!(seg.series, phantom.series_uid);
    assert_eq!(seg.description, "Anatomy");
    let names: Vec<_> = seg
        .structures
        .iter()
        .map(|s| (s.number, &*s.name))
        .collect();
    assert_eq!(names, [(3, "Body"), (7, "Rod")]);
    assert!(
        seg.structures
            .iter()
            .all(|s| s.made == "AUTOMATIC" && s.program == "A model")
    );
    let placed = seg.place(&series).unwrap();
    assert_eq!(placed.unplaced, 0);
    assert!(placed.outlines(0, 3).is_empty());
    for k in [1, 11] {
        assert_eq!(placed.outlines(k, 7).len(), 1, "slice {k}");
    }

    let none = label_map(
        &series,
        &std::fs::read(&files[4]).unwrap(),
        &about,
        &[],
        |_| None,
    );
    assert!(
        none.unwrap_err()
            .to_string()
            .contains("no structure was found")
    );
}

/// Change a mask's file before it is read.
fn changed(
    path: &std::path::Path,
    change: impl FnOnce(&mut dicom_object::DefaultDicomObject),
) -> Vec<u8> {
    let mut o = dicom_object::open_file(path).unwrap();
    change(&mut o);
    let mut out = Vec::new();
    o.write_all(&mut out).unwrap();
    out
}

/// The phantom's scan and its mask, stored a byte a pixel (FRACTIONAL):
/// `value` for what is in and `other` for the rest.
fn fractional(name: &str, value: u8, other: u8, last: u8) -> Result<Placed, String> {
    use dicom_core::{DataElement, PrimitiveValue, VR};
    use dicom_dictionary_std::tags;
    let p = Phantom::default();
    let dir = tempfile::tempdir().unwrap();
    write_phantom(&dir.path().join("ct"), &p).unwrap();
    let file = dir.path().join("mask.dcm");
    patina_radiology::testing::write_named_mask(&file, &p, "MANUAL", [name, "Rod"]).unwrap();
    let bytes = changed(&file, |o| {
        let bits = o
            .element(tags::PIXEL_DATA)
            .unwrap()
            .to_bytes()
            .unwrap()
            .into_owned();
        // The first structure alone, as these files have it.
        let half = (p.size * p.size) as usize * p.slices;
        let on = |i: usize| bits[i / 8] >> (i % 8) & 1 == 1;
        let mut shares: Vec<u8> = (0..half)
            .map(|i| if on(i) { value } else { other })
            .collect();
        *shares.last_mut().unwrap() = last;
        let frames = o.take(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE).unwrap();
        let frames = frames.items().unwrap();
        let seq = |tag, v: Vec<_>| {
            DataElement::new(tag, VR::SQ, dicom_core::value::DataSetSequence::from(v))
        };
        o.put(seq(
            tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            frames[..p.slices].to_vec(),
        ));
        let named = o.take(tags::SEGMENT_SEQUENCE).unwrap();
        o.put(seq(
            tags::SEGMENT_SEQUENCE,
            named.items().unwrap()[..1].to_vec(),
        ));
        let text = |tag, vr, v: &str| DataElement::new(tag, vr, PrimitiveValue::from(v));
        o.put(text(tags::SEGMENTATION_TYPE, VR::CS, "FRACTIONAL"));
        o.put(text(tags::NUMBER_OF_FRAMES, VR::IS, &p.slices.to_string()));
        o.put(DataElement::new(
            tags::BITS_ALLOCATED,
            VR::US,
            PrimitiveValue::from(8u16),
        ));
        o.put(DataElement::new(
            tags::PIXEL_DATA,
            VR::OB,
            PrimitiveValue::from(shares),
        ));
    });
    let series = scan(&dir.path().join("ct")).unwrap().remove(0);
    Segmentation::read(&bytes)
        .and_then(|s| s.place(&series))
        .map_err(|e| e.to_string())
}

/// A mask of shares where each pixel is all in or all out has an edge: the
/// same one as the mask kept as bits. One of real shares has none.
#[test]
fn shares_that_are_all_or_nothing_have_an_edge() {
    let p = Phantom::default();
    let bits = placed(&p, &p).unwrap();
    for value in [1, 255] {
        let m = fractional("Body", value, 0, 0).unwrap();
        assert_eq!(m.outlines(5, 1), bits.outlines(5, 1), "{value}");
    }
    let e = fractional("Body", 255, 0, 128).unwrap_err();
    assert!(e.contains("a probability or a share"), "{e}");
}

/// The I-SPY trials' masks say why a pixel is out: 0 is what is in.
#[test]
fn a_functional_tumour_volume_is_where_nothing_took_a_pixel_out() {
    let p = Phantom::default();
    let bits = placed(&p, &p).unwrap();
    let m = fractional("VOLSER Analysis Mask", 0, 33, 32).unwrap();
    assert_eq!(m.structures()[0].name, "Functional tumour volume");
    assert_eq!(m.outlines(5, 1), bits.outlines(5, 1));
}

/// A mask that names no scan, or one nobody published, goes on the scan a list
/// has it down for, if both share a frame of reference: also on slices that
/// face another way.
#[test]
fn a_listed_mask_can_go_by_its_frame_of_reference() {
    use dicom_dictionary_std::tags;
    let dir = tempfile::tempdir().unwrap();
    let p = Phantom::default();
    let file = dir.path().join("mask.dcm");
    write_mask(&file, &p, "MANUAL").unwrap();
    let unnamed = changed(&file, |o| {
        o.remove_element(tags::REFERENCED_SERIES_SEQUENCE);
    });
    let of = |name: &str, scan_of: Phantom| {
        let to = dir.path().join(name);
        write_phantom(&to, &scan_of).unwrap();
        scan(&to).unwrap().remove(0)
    };
    let other = |frame: &str| Phantom {
        series_uid: "1.2.826.0.1.3680043.10.1234.2".into(),
        frame_of_reference: frame.into(),
        ..Phantom::default()
    };
    let same = of("same", other(&p.frame_of_reference));
    let read = |b: &[u8]| Published::read(b).unwrap();
    let e = read(&unnamed).place(&same).unwrap_err().to_string();
    assert!(e.contains("doesn't say which scan"), "{e}");
    let want = placed(&p, &p).unwrap().outlines(5, 2);
    let m = read(&unnamed).place_listed(&same).unwrap();
    assert_eq!(m.outlines(5, 2), want);
    let named = std::fs::read(&file).unwrap();
    assert!(read(&named).place(&same).is_err());
    let m = read(&named).place_listed(&same).unwrap();
    assert_eq!(m.outlines(5, 2), want);

    let apart = of("apart", other("1.2.3"));
    assert!(read(&named).place_listed(&apart).is_err());

    // Each pixel of the turned scan is in what lies there in the patient.
    let mut turned = same.clone();
    turned.orientation = Some([0.0, 1.0, 0.0, 0.0, 0.0, -1.0]);
    for (k, s) in turned.slices.iter_mut().enumerate() {
        let x = -90.0 + 3.3 * k as f64;
        (s.position, s.location) = (Some([x, -101.0, 26.0]), Some(-x));
    }
    let m = read(&named).place_listed(&turned).unwrap();
    let [row, col] = turned.pixel_spacing.unwrap();
    let o = turned.orientation.unwrap();
    let mut seen = 0;
    for (k, s) in turned.slices.iter().enumerate() {
        let loops = m.outlines(k, 1);
        for y in 0..turned.rows {
            for x in 0..turned.cols {
                let (h, v) = (f64::from(x) * col, f64::from(y) * row);
                let at = [0, 1, 2].map(|i| s.position.unwrap()[i] + o[i] * h + o[3 + i] * v);
                let [i, j] = [at[0], at[1]].map(|mm| ((mm + 100.0) / 0.8).round());
                let z = at[2] / p.spacing_mm;
                // Beyond the mask, or halfway between two of its pixels.
                let on = 0.0..f64::from(p.size);
                if !on.contains(&i) || !on.contains(&j) || !(0.0..=11.0).contains(&z) {
                    continue;
                }
                if (z.fract() - 0.5).abs() < 1e-3 {
                    continue;
                }
                let body = phantom_hu(&p, z.round() as usize, i as u32, j as u32) >= 0;
                seen += usize::from(body);
                assert_eq!(
                    inside(&loops, [f64::from(x) + 0.5, f64::from(y) + 0.5]),
                    body,
                    "slice {k}, pixel {x}, {y}"
                );
            }
        }
    }
    assert!(seen > 100, "{seen}");
}
