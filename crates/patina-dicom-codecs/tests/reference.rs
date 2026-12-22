//! Decoding agrees, sample for sample, with the C libraries these decoders
//! replaced. Each file in `data` was written with a `.raw` beside it holding
//! what CharLS 2.4.5 (JPEG-LS) or libjpeg-turbo 3 (12-bit JPEG) decoded it
//! to, little endian and interleaved by pixel. The picture is synthetic.

use dicom_core::value::PixelFragmentSequence;
use dicom_core::{DataElement, PrimitiveValue, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::{DefaultDicomObject, FileMetaTableBuilder, InMemDicomObject};
use patina_dicom_codecs::decode_frame;

const WIDTH: u16 = 37;
const HEIGHT: u16 = 29;

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// A DICOM object with `frames` as its compressed frames, one fragment each.
fn object(ts: &str, bits: u16, spp: u16, frames: Vec<Vec<u8>>) -> DefaultDicomObject {
    let mut obj = InMemDicomObject::new_empty();
    let mut put = |t, vr, v: PrimitiveValue| obj.put(DataElement::new(t, vr, v));
    put(tags::SOP_CLASS_UID, VR::UI, uids::CT_IMAGE_STORAGE.into());
    put(tags::SOP_INSTANCE_UID, VR::UI, "1.2.3.5".into());
    put(tags::ROWS, VR::US, HEIGHT.into());
    put(tags::COLUMNS, VR::US, WIDTH.into());
    put(tags::SAMPLES_PER_PIXEL, VR::US, spp.into());
    put(tags::BITS_ALLOCATED, VR::US, bits.into());
    put(
        tags::NUMBER_OF_FRAMES,
        VR::IS,
        frames.len().to_string().into(),
    );
    obj.put(DataElement::new(
        tags::PIXEL_DATA,
        VR::OB,
        PixelFragmentSequence::new(vec![], frames),
    ));
    obj.with_meta(FileMetaTableBuilder::new().transfer_syntax(ts))
        .unwrap()
}

#[test]
fn decodes_what_charls_and_libjpeg_turbo_decoded() {
    for (name, ts, bits, spp) in [
        ("gray12-lossless.jls", uids::JPEGLS_LOSSLESS, 16, 1),
        ("gray12-near2.jls", uids::JPEGLS_NEAR_LOSSLESS, 16, 1),
        ("rgb8-by-sample.jls", uids::JPEGLS_LOSSLESS, 8, 3),
        ("rgb8-by-line.jls", uids::JPEGLS_LOSSLESS, 8, 3),
        // CharLS gave this one plane by plane; the .raw is interleaved.
        ("rgb8-by-plane.jls", uids::JPEGLS_LOSSLESS, 8, 3),
        ("gray12.jpg", uids::JPEG_EXTENDED12_BIT, 16, 1),
        ("rgb12-420.jpg", uids::JPEG_EXTENDED12_BIT, 16, 3),
    ] {
        let obj = object(ts, bits, spp, vec![data(name)]);
        let got = decode_frame(&obj, 1).unwrap().expect(name);
        assert_eq!(got.samples_per_pixel, spp, "{name}");
        assert!(got.bytes == data(&format!("{name}.raw")), "{name} differs");
    }
}

#[test]
fn picks_the_frame_and_refuses_what_it_cannot_read() {
    let two = vec![data("gray12-lossless.jls"), data("gray12-near2.jls")];
    let obj = object(uids::JPEGLS_NEAR_LOSSLESS, 16, 1, two);
    let second = decode_frame(&obj, 2).unwrap().unwrap();
    assert!(second.bytes == data("gray12-near2.jls.raw"));
    assert!(decode_frame(&obj, 0).is_err());
    assert!(decode_frame(&obj, 3).is_err());

    // Other compressions are left to DICOM-rs.
    let j2k = object(uids::JPEG2000_LOSSLESS, 16, 1, vec![vec![0; 8]]);
    assert!(decode_frame(&j2k, 1).unwrap().is_none());

    // Damaged data is an error, not a partial picture.
    for (name, ts) in [
        ("gray12-lossless.jls", uids::JPEGLS_LOSSLESS),
        ("gray12.jpg", uids::JPEG_EXTENDED12_BIT),
    ] {
        let mut cut = data(name);
        cut.truncate(cut.len() / 2);
        assert!(decode_frame(&object(ts, 16, 1, vec![cut]), 1).is_err());
    }
    // 12-bit samples do not fit 8 allocated bits.
    let narrow = object(
        uids::JPEGLS_LOSSLESS,
        8,
        1,
        vec![data("gray12-lossless.jls")],
    );
    assert!(decode_frame(&narrow, 1).is_err());
}
