//! Pixel data for WADO-RS frames and rendered images.
//!
//! Frames come back as stored when the caller accepts that (`as_stored`):
//! native pixel data split per frame, or each frame's compressed bitstream
//! from the encapsulated fragments. Otherwise compressed frames are decoded
//! to native little-endian samples. Decoding uses DICOM-rs's pure-Rust
//! codecs (JPEG, RLE, deflate); JPEG-LS, JPEG 2000 and 12-bit JPEG need
//! the `c-codecs` feature.

use dicom_dictionary_std::tags;
use dicom_object::DefaultDicomObject;
use dicom_pixeldata::PixelDecoder;

use crate::{Error, Result, int, open};

/// Explicit VR Little Endian: what decoded frames are.
pub const EXPLICIT_LE: &str = "1.2.840.10008.1.2.1";

/// Some frames of one instance.
#[derive(Debug)]
pub struct Frames {
    /// The transfer syntax the frames are in.
    pub transfer_syntax: String,
    /// Whether they are compressed bitstreams (encapsulated).
    pub compressed: bool,
    pub frames: Vec<Vec<u8>>,
}

fn is_native(ts: &str) -> bool {
    matches!(
        ts,
        "1.2.840.10008.1.2" | "1.2.840.10008.1.2.1" | "1.2.840.10008.1.2.2"
    )
}

/// Frames `wanted` (numbered from 1) of a Part 10 file.
pub fn frames(bytes: &[u8], wanted: &[u32], as_stored: bool) -> Result<Frames> {
    let obj = open(bytes, false)?;
    let ts = obj
        .meta()
        .transfer_syntax()
        .trim_end_matches('\0')
        .to_owned();
    let count = int(&obj, tags::NUMBER_OF_FRAMES).unwrap_or(1).max(1) as u32;
    if let Some(&bad) = wanted.iter().find(|&&f| f == 0 || f > count) {
        return Err(Error::NotFound(format!(
            "frame {bad} (the instance has {count})"
        )));
    }
    if is_native(&ts) {
        let all = native_frames(&obj, count)?;
        return Ok(Frames {
            transfer_syntax: ts,
            compressed: false,
            frames: wanted
                .iter()
                .map(|&f| all[f as usize - 1].to_vec())
                .collect(),
        });
    }
    if as_stored {
        let all = encapsulated_frames(&obj, count)?;
        return Ok(Frames {
            transfer_syntax: ts,
            compressed: true,
            frames: wanted
                .iter()
                .map(|&f| all[f as usize - 1].clone())
                .collect(),
        });
    }
    let mut out = Vec::new();
    for &f in wanted {
        match obj.decode_pixel_data_frame(f - 1) {
            Ok(d) => out.push(d.data().to_vec()),
            Err(e) => match jpeg12_frame(&obj, &ts, f, count)? {
                Some(native) => out.push(native.bytes),
                None => {
                    return Err(Error::NotDicom(format!(
                        "cannot decode frame {f} ({ts}): {e}"
                    )));
                }
            },
        }
    }
    Ok(Frames {
        transfer_syntax: EXPLICIT_LE.into(),
        compressed: false,
        frames: out,
    })
}

fn pixel_element(obj: &DefaultDicomObject) -> Result<&dicom_object::mem::InMemElement> {
    obj.element(tags::PIXEL_DATA)
        .map_err(|_| Error::NotFound("pixel data (the instance has none)".into()))
}

fn native_frames(obj: &DefaultDicomObject, count: u32) -> Result<Vec<&[u8]>> {
    let rows = int(obj, tags::ROWS).unwrap_or(0) as usize;
    let cols = int(obj, tags::COLUMNS).unwrap_or(0) as usize;
    let spp = int(obj, tags::SAMPLES_PER_PIXEL).unwrap_or(1) as usize;
    let bits = int(obj, tags::BITS_ALLOCATED).unwrap_or(16) as usize;
    if !bits.is_multiple_of(8) {
        return Err(Error::NotDicom(format!(
            "{bits}-bit pixel data cannot be split into frames"
        )));
    }
    let len = rows * cols * spp * bits / 8;
    let e = pixel_element(obj)?;
    let data = e
        .value()
        .to_bytes()
        .map_err(|e| Error::NotDicom(format!("pixel data: {e}")))?;
    if len == 0 || data.len() < len * count as usize {
        return Err(Error::NotDicom(format!(
            "pixel data has {} bytes, not {count} frames of {len}",
            data.len()
        )));
    }
    // to_bytes borrows for primitive values, so the frames can borrow too.
    let std::borrow::Cow::Borrowed(data) = data else {
        return Err(Error::NotDicom(
            "pixel data is not in memory as bytes".into(),
        ));
    };
    Ok((0..count as usize)
        .map(|k| &data[k * len..(k + 1) * len])
        .collect())
}

/// Each frame's bitstream: one fragment per frame, all fragments for a
/// single frame, or fragments grouped by the Basic Offset Table.
fn encapsulated_frames(obj: &DefaultDicomObject, count: u32) -> Result<Vec<Vec<u8>>> {
    let e = pixel_element(obj)?;
    let fragments = e
        .value()
        .fragments()
        .ok_or_else(|| Error::NotDicom("compressed pixel data is not encapsulated".into()))?;
    let offsets = e.value().offset_table().unwrap_or(&[]);
    let count = count as usize;
    if count == 1 {
        return Ok(vec![fragments.concat()]);
    }
    if fragments.len() == count {
        return Ok(fragments.to_vec());
    }
    if offsets.len() != count {
        return Err(Error::NotDicom(format!(
            "{} fragments for {count} frames and no offset table to group them",
            fragments.len()
        )));
    }
    // Offsets count from the first fragment's item tag; each item has an
    // 8-byte header.
    let mut out = vec![Vec::new(); count];
    let mut at = 0u64;
    for f in fragments {
        let frame = offsets
            .iter()
            .rposition(|&o| u64::from(o) <= at)
            .unwrap_or(0);
        out[frame].extend_from_slice(f);
        at += 8 + f.len() as u64;
    }
    Ok(out)
}

/// One frame (from 1) as a JPEG or PNG for people to look at: the file's
/// own window, or one from the pixel values when it has none.
pub fn rendered(bytes: &[u8], frame: u32, png: bool) -> Result<Vec<u8>> {
    let obj = open(bytes, false)?;
    let count = int(&obj, tags::NUMBER_OF_FRAMES).unwrap_or(1).max(1) as u32;
    if frame == 0 || frame > count {
        return Err(Error::NotFound(format!(
            "frame {frame} (the instance has {count})"
        )));
    }
    let d = match obj.decode_pixel_data_frame(frame - 1) {
        Ok(d) => d,
        Err(e) => {
            let ts = obj
                .meta()
                .transfer_syntax()
                .trim_end_matches('\0')
                .to_owned();
            let native = jpeg12_frame(&obj, &ts, frame, count)?
                .ok_or_else(|| Error::NotDicom(format!("cannot decode frame {frame}: {e}")))?;
            let one = native.into_object(&obj);
            return render(
                &one.decode_pixel_data_frame(0)
                    .map_err(|e| Error::NotDicom(format!("cannot decode frame {frame}: {e}")))?,
                frame,
                png,
            );
        }
    };
    render(&d, frame, png)
}

fn render(d: &dicom_pixeldata::DecodedPixelData<'_>, frame: u32, png: bool) -> Result<Vec<u8>> {
    let options = dicom_pixeldata::ConvertOptions::new()
        .with_voi_lut(dicom_pixeldata::VoiLutOption::First)
        .force_8bit();
    let img = d
        .to_dynamic_image_with_options(0, &options)
        .or_else(|_| {
            let o = dicom_pixeldata::ConvertOptions::new()
                .with_voi_lut(dicom_pixeldata::VoiLutOption::Normalize)
                .force_8bit();
            d.to_dynamic_image_with_options(0, &o)
        })
        .map_err(|e| Error::NotDicom(format!("cannot render frame {frame}: {e}")))?;
    let mut out = std::io::Cursor::new(Vec::new());
    let format = if png {
        image::ImageFormat::Png
    } else {
        image::ImageFormat::Jpeg
    };
    let img = if img.color().has_color() {
        image::DynamicImage::ImageRgb8(img.to_rgb8())
    } else {
        image::DynamicImage::ImageLuma8(img.to_luma8())
    };
    img.write_to(&mut out, format)
        .map_err(|e| Error::NotDicom(format!("encoding the image: {e}")))?;
    Ok(out.into_inner())
}

/// One frame decoded to native samples, outside DICOM-rs.
struct Native {
    bytes: Vec<u8>,
    samples_per_pixel: u16,
}

impl Native {
    /// `obj` with this frame as its only, native, pixel data, so DICOM-rs
    /// can window and render it.
    fn into_object(self, obj: &DefaultDicomObject) -> DefaultDicomObject {
        use dicom_core::{DataElement, PrimitiveValue, VR};
        let mut one = obj.clone();
        one.put(DataElement::new(
            tags::PIXEL_DATA,
            VR::OW,
            PrimitiveValue::from(self.bytes),
        ));
        one.put(DataElement::new(
            tags::NUMBER_OF_FRAMES,
            VR::IS,
            PrimitiveValue::from("1"),
        ));
        one.put(DataElement::new(
            tags::SAMPLES_PER_PIXEL,
            VR::US,
            PrimitiveValue::from(self.samples_per_pixel),
        ));
        if self.samples_per_pixel == 3 {
            one.put(DataElement::new(
                tags::PHOTOMETRIC_INTERPRETATION,
                VR::CS,
                PrimitiveValue::from("RGB"),
            ));
            one.put(DataElement::new(
                tags::PLANAR_CONFIGURATION,
                VR::US,
                PrimitiveValue::from(0u16),
            ));
        }
        one.update_meta(|m| m.transfer_syntax = EXPLICIT_LE.to_owned());
        one
    }
}

/// Frame `f` decoded by libjpeg-turbo when it is 12-bit JPEG, which
/// DICOM-rs's JPEG decoder refuses; `None` for anything else.
#[cfg(feature = "c-codecs")]
fn jpeg12_frame(obj: &DefaultDicomObject, ts: &str, f: u32, count: u32) -> Result<Option<Native>> {
    // JPEG baseline and extended, whose 12-bit frames DICOM-rs refuses.
    const JPEG_LOSSY: [&str; 2] = ["1.2.840.10008.1.2.4.50", "1.2.840.10008.1.2.4.51"];
    if !JPEG_LOSSY.contains(&ts) || int(obj, tags::BITS_ALLOCATED) != Some(16) {
        return Ok(None);
    }
    let all = encapsulated_frames(obj, count)?;
    let d = patina_jpeg12::decode(&all[f as usize - 1])
        .map_err(|e| Error::NotDicom(format!("cannot decode frame {f} ({ts}): {e}")))?;
    Ok(Some(Native {
        bytes: d.samples.iter().flat_map(|s| s.to_le_bytes()).collect(),
        samples_per_pixel: d.samples_per_pixel,
    }))
}

#[cfg(not(feature = "c-codecs"))]
fn jpeg12_frame(_: &DefaultDicomObject, _: &str, _: u32, _: u32) -> Result<Option<Native>> {
    Ok(None)
}

#[cfg(all(test, feature = "c-codecs"))]
mod tests {
    use dicom_core::value::PixelFragmentSequence;
    use dicom_core::{DataElement, PrimitiveValue, VR};
    use dicom_dictionary_std::uids;
    use dicom_object::{FileMetaTableBuilder, InMemDicomObject};

    use super::*;

    /// A 12-bit JPEG Extended CT file, its scan header written as old GE
    /// scanners do (spectral end 0), and the samples it was made from.
    fn jpeg12_file() -> (Vec<u8>, Vec<u16>) {
        let (w, h) = (32u16, 16u16);
        let samples: Vec<u16> = (0..u32::from(w) * u32::from(h))
            .map(|i| (i * 7 % 4000) as u16)
            .collect();
        let mut jpeg = patina_jpeg12::encode_gray(w.into(), h.into(), &samples, 100).unwrap();
        let sos = jpeg.windows(2).position(|m| m == [0xFF, 0xDA]).unwrap();
        jpeg[sos + 8] = 0; // Se, after Ls (2), Ns, Cs, Td/Ta, Ss
        let mut obj = InMemDicomObject::new_empty();
        let mut put = |t, vr, v: PrimitiveValue| obj.put(DataElement::new(t, vr, v));
        put(tags::SOP_CLASS_UID, VR::UI, uids::CT_IMAGE_STORAGE.into());
        put(tags::SOP_INSTANCE_UID, VR::UI, "1.2.3.5".into());
        put(tags::ROWS, VR::US, h.into());
        put(tags::COLUMNS, VR::US, w.into());
        put(tags::SAMPLES_PER_PIXEL, VR::US, 1u16.into());
        put(
            tags::PHOTOMETRIC_INTERPRETATION,
            VR::CS,
            "MONOCHROME2".into(),
        );
        put(tags::BITS_ALLOCATED, VR::US, 16u16.into());
        put(tags::BITS_STORED, VR::US, 12u16.into());
        put(tags::HIGH_BIT, VR::US, 11u16.into());
        put(tags::PIXEL_REPRESENTATION, VR::US, 0u16.into());
        put(tags::WINDOW_CENTER, VR::DS, "2000".into());
        put(tags::WINDOW_WIDTH, VR::DS, "4000".into());
        obj.put(DataElement::new(
            tags::PIXEL_DATA,
            VR::OB,
            PixelFragmentSequence::new(vec![], vec![jpeg]),
        ));
        let mut out = Vec::new();
        obj.with_meta(FileMetaTableBuilder::new().transfer_syntax(uids::JPEG_EXTENDED12_BIT))
            .unwrap()
            .write_all(&mut out)
            .unwrap();
        (out, samples)
    }

    #[test]
    fn decodes_and_renders_12_bit_jpeg() {
        let (file, samples) = jpeg12_file();
        let f = frames(&file, &[1], false).unwrap();
        assert_eq!(f.transfer_syntax, EXPLICIT_LE);
        let got: Vec<u16> = f.frames[0]
            .chunks(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(got.len(), samples.len());
        let worst = got.iter().zip(&samples).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(worst <= Some(8), "{worst:?}");
        let png = rendered(&file, 1, true).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        assert!(matches!(rendered(&file, 2, true), Err(Error::NotFound(_))));
    }
}
