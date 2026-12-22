//! Bulk data (PS3.18 8.3.5 and F.2.6): binary values that WADO-RS
//! metadata names by a `BulkDataURI` instead of sending inline, and the
//! values themselves for the bulkdata resource.
//!
//! As Orthanc does, every binary value at the top level of an instance
//! (Pixel Data and any other OB, OD, OF, OL, OV, OW or UN attribute) is
//! sent by reference, at `{instance}/bulk/{tag}`. Binary values inside
//! sequences stay inline, which PS3.18 also allows: they are small, and a
//! reference would need a path through the sequence. Dataset trailing
//! padding (FFFC,FFFC) is left out.

use dicom_core::Tag;
use dicom_core::value::Value as DicomValue;
use serde_json::Value;

use crate::{Error, Result, numbers, open};

const BINARY: [&str; 7] = ["OB", "OD", "OF", "OL", "OV", "OW", "UN"];
/// Pixel Data, Float Pixel Data and Double Float Pixel Data.
const PIXELS: [&str; 3] = ["7FE00010", "7FE00008", "7FE00009"];

/// One instance's attributes as DICOM JSON (PS3.18 F.2), for WADO-RS
/// metadata, with binary values referred to under `instance_url` (the
/// instance's absolute WADO-RS URL). The file meta group is left out.
pub fn metadata(bytes: &[u8], instance_url: &str) -> Result<Value> {
    let obj = open(bytes, false)?;
    let mut v = dicom_json::to_value(&*obj).map_err(|e| Error::NotDicom(e.to_string()))?;
    numbers(&mut v);
    let Value::Object(attrs) = &mut v else {
        return Ok(v);
    };
    attrs.remove("FFFCFFFC");
    for (tag, a) in attrs.iter_mut() {
        let Value::Object(m) = a else { continue };
        let vr = m.get("vr").and_then(Value::as_str).unwrap_or("");
        if !BINARY.contains(&vr) {
            continue;
        }
        // dicom-json writes encapsulated Pixel Data as just its VR.
        if m.remove("InlineBinary").is_some() || PIXELS.contains(&tag.as_str()) {
            m.insert(
                "BulkDataURI".into(),
                Value::String(format!("{instance_url}/bulk/{}", tag.to_ascii_lowercase())),
            );
        }
    }
    Ok(v)
}

/// The value of one top-level attribute, named by its tag as eight hex
/// digits (`7fe00010`), for the bulkdata resource: one part holding the
/// value's bytes, or for encapsulated Pixel Data the Basic Offset Table and
/// then each fragment, one part each, as Orthanc gives them.
pub fn bulk(bytes: &[u8], tag: &str) -> Result<Vec<Vec<u8>>> {
    let t = parse_tag(tag)?;
    let obj = open(bytes, false)?;
    let e = obj
        .element_opt(t)
        .map_err(|e| Error::NotDicom(e.to_string()))?
        .ok_or_else(|| Error::NotFound(format!("attribute {tag}")))?;
    match e.value() {
        DicomValue::Primitive(p) => Ok(vec![p.to_bytes().into_owned()]),
        DicomValue::PixelSequence(seq) => {
            let table: Vec<u8> = seq
                .offset_table()
                .iter()
                .flat_map(|o| o.to_le_bytes())
                .collect();
            let mut parts = vec![table];
            parts.extend(seq.fragments().iter().cloned());
            Ok(parts)
        }
        DicomValue::Sequence(_) => Err(Error::Missing(
            "bulk data (a sequence's values are in the metadata)",
        )),
    }
}

fn parse_tag(tag: &str) -> Result<Tag> {
    let bad = || Error::Missing("bulk data tag: eight hex digits such as 7fe00010");
    if tag.len() != 8 || !tag.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad());
    }
    let n = u32::from_str_radix(tag, 16).map_err(|_| bad())?;
    Ok(Tag((n >> 16) as u16, n as u16))
}

#[cfg(test)]
mod tests {
    use dicom_core::value::PixelFragmentSequence;
    use dicom_core::{DataElement, PrimitiveValue, VR};
    use dicom_dictionary_std::{tags, uids};
    use dicom_object::{FileMetaTableBuilder, InMemDicomObject};

    use super::*;

    /// A two-frame JPEG Baseline file with a private OB attribute, as bytes.
    fn encapsulated() -> Vec<u8> {
        let mut obj = InMemDicomObject::new_empty();
        let mut put = |t, vr, v: PrimitiveValue| obj.put(DataElement::new(t, vr, v));
        put(tags::SOP_CLASS_UID, VR::UI, uids::CT_IMAGE_STORAGE.into());
        put(tags::SOP_INSTANCE_UID, VR::UI, "1.2.3.4".into());
        put(tags::PATIENT_ID, VR::LO, "P-1".into());
        put(Tag(0x0043, 0x1028), VR::OB, vec![1u8, 2, 3, 4].into());
        obj.put(DataElement::new(
            tags::PIXEL_DATA,
            VR::OB,
            PixelFragmentSequence::new(vec![0u32, 10], vec![vec![7u8; 2], vec![9u8; 4]]),
        ));
        let mut out = Vec::new();
        obj.with_meta(FileMetaTableBuilder::new().transfer_syntax(uids::JPEG_BASELINE8_BIT))
            .unwrap()
            .write_all(&mut out)
            .unwrap();
        out
    }

    #[test]
    fn binary_values_go_by_reference() {
        let m = metadata(&encapsulated(), "http://x/i").unwrap();
        assert_eq!(m["7FE00010"]["BulkDataURI"], "http://x/i/bulk/7fe00010");
        assert_eq!(m["7FE00010"]["vr"], "OB");
        assert_eq!(m["00431028"]["BulkDataURI"], "http://x/i/bulk/00431028");
        assert!(m["00431028"].get("InlineBinary").is_none());
        assert_eq!(m["00100020"]["Value"][0], "P-1");
        assert!(m.get("00020010").is_none(), "no file meta group");
    }

    #[test]
    fn bulk_gives_values_and_fragments() {
        let b = encapsulated();
        assert_eq!(bulk(&b, "00431028").unwrap(), vec![vec![1, 2, 3, 4]]);
        assert_eq!(
            bulk(&b, "7FE00010").unwrap(),
            vec![vec![0, 0, 0, 0, 10, 0, 0, 0], vec![7; 2], vec![9; 4]],
            "the offset table, then each fragment"
        );
        assert!(matches!(bulk(&b, "00100010"), Err(Error::NotFound(_))));
        assert!(matches!(bulk(&b, "7fe0"), Err(Error::Missing(_))));
        assert!(matches!(bulk(&b, "+0100010"), Err(Error::Missing(_))));
    }
}
