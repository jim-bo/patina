//! The same series through each way a source can deliver it: files on
//! disk, Part 10 bytes in memory, and DICOM JSON plus server-decoded
//! frames (as a DICOMweb server gives them). All must agree slice for
//! slice, value for value.

use patina_radiology::testing::{Phantom, phantom_hu, write_phantom};
use patina_radiology::{
    DiskSource, SeriesSource, SlicePixels, Values, decode_pixels, header_from_part10,
    series_from_headers, series_from_json,
};

#[test]
fn disk_memory_and_dicomweb_agree() {
    let dir = tempfile::tempdir().unwrap();
    let p = Phantom {
        shuffle: true,
        ..Phantom::default()
    };
    let files = write_phantom(dir.path(), &p).unwrap();

    let disk = DiskSource {
        path: dir.path().to_path_buf(),
    };
    let from_disk = pollster::block_on(disk.series()).unwrap();
    assert_eq!(from_disk.len(), 1);
    let a = &from_disk[0];

    let bytes: Vec<Vec<u8>> = files.iter().map(|f| std::fs::read(f).unwrap()).collect();
    let headers = bytes
        .iter()
        .enumerate()
        .map(|(i, b)| header_from_part10(b, format!("mem:{i}")).unwrap())
        .collect();
    let from_memory = series_from_headers(headers);
    let b = &from_memory[0];

    let json = serde_json::Value::Array(
        bytes
            .iter()
            .map(|b| patina_dicom_store::metadata(b, "http://x").unwrap())
            .collect(),
    );
    let from_json = series_from_json(&json);
    let c = &from_json[0];

    for s in [b, c] {
        assert_eq!(s.slices.len(), a.slices.len());
        assert_eq!(
            (s.rows, s.cols, s.modality.as_str()),
            (a.rows, a.cols, "CT")
        );
        assert_eq!(
            (s.bits_allocated, s.bits_stored, s.signed),
            (a.bits_allocated, a.bits_stored, a.signed)
        );
        assert_eq!(s.pixel_spacing, a.pixel_spacing);
        assert_eq!(s.slice_spacing, a.slice_spacing);
        assert_eq!(s.default_window(), a.default_window());
        let uids = |s: &patina_radiology::Series| {
            s.slices
                .iter()
                .map(|x| x.sop_instance_uid.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(uids(s), uids(a), "same patient order");
    }

    for k in [0, a.slices.len() / 2, a.slices.len() - 1] {
        let on_disk = pollster::block_on(disk.pixels(a, k)).unwrap();
        let want = decode_pixels(a, k, on_disk).unwrap();
        // A DICOMweb server's decoded frame: the file's native pixel bytes.
        let file = bytes
            .iter()
            .find(|b| {
                header_from_part10(b, "").unwrap().sop_instance == c.slices[k].sop_instance_uid
            })
            .unwrap();
        let frame = patina_dicom_store::frames(file, &[1], false).unwrap();
        let got = decode_pixels(c, k, SlicePixels::Native(frame.frames[0].clone())).unwrap();
        let (Values::I16(w), Values::I16(g)) = (&want.values, &got.values) else {
            panic!("CT in Hounsfield units fits i16");
        };
        assert_eq!(w, g, "slice {k}");
        // And both are the phantom's values.
        assert_eq!(f32::from(phantom_hu(&p, k, 3, 5)), want.get(3, 5).unwrap());
    }
}
