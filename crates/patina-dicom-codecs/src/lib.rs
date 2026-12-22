//! Pure-Rust decoders for two DICOM compressions that DICOM-rs needs a C
//! library for (JPEG-LS) or does not read (12-bit JPEG, DICOM's lossy JPEG
//! Extended). They stand in where DICOM-rs's own decoder returns an error:
//! the DICOM archive's WADO frames, and the slice viewer.

use std::borrow::Cow;

use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::DefaultDicomObject;
use j2k_core::PixelFormat;

/// Why a frame could not be decoded.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Error(String);

pub type Result<T> = std::result::Result<T, Error>;

/// One frame decoded to native samples: little endian, interleaved by
/// pixel, in as many bytes as Bits Allocated says.
#[derive(Debug)]
pub struct Native {
    pub bytes: Vec<u8>,
    pub samples_per_pixel: u16,
    /// The decoder turned YCbCr into RGB. JPEG-LS samples come as they were
    /// stored, in the file's own photometric interpretation.
    converted_to_rgb: bool,
}

impl Native {
    /// `obj` with this frame as its only, native, pixel data, so DICOM-rs
    /// can read, window and render it.
    pub fn into_object(self, obj: &DefaultDicomObject) -> DefaultDicomObject {
        let mut one = obj.clone();
        let mut put = |tag, vr, v: PrimitiveValue| one.put(DataElement::new(tag, vr, v));
        put(tags::PIXEL_DATA, VR::OW, self.bytes.into());
        put(tags::NUMBER_OF_FRAMES, VR::IS, "1".into());
        put(
            tags::SAMPLES_PER_PIXEL,
            VR::US,
            self.samples_per_pixel.into(),
        );
        if self.samples_per_pixel > 1 {
            put(tags::PLANAR_CONFIGURATION, VR::US, 0u16.into());
        }
        if self.converted_to_rgb {
            put(tags::PHOTOMETRIC_INTERPRETATION, VR::CS, "RGB".into());
        }
        one.update_meta(|m| m.transfer_syntax = uids::EXPLICIT_VR_LITTLE_ENDIAN.to_owned());
        one
    }
}

/// Decode `frame` (from 1) when it is JPEG-LS or 12-bit JPEG; `None` for
/// any other transfer syntax.
pub fn decode_frame(obj: &DefaultDicomObject, frame: u32) -> Result<Option<Native>> {
    let ts = obj.meta().transfer_syntax().trim_end_matches('\0');
    let bits = int(obj, tags::BITS_ALLOCATED).unwrap_or(0);
    let jpegls = [uids::JPEGLS_LOSSLESS, uids::JPEGLS_NEAR_LOSSLESS].contains(&ts);
    // DICOM-rs reads 8-bit JPEG; 12 bits need 16 allocated.
    let jpeg12 = [uids::JPEG_BASELINE8_BIT, uids::JPEG_EXTENDED12_BIT].contains(&ts) && bits == 16;
    if !jpegls && !jpeg12 {
        return Ok(None);
    }
    let all = encapsulated_frames(obj)?;
    let data = frame
        .checked_sub(1)
        .and_then(|i| all.get(i as usize))
        .ok_or_else(|| Error(format!("no frame {frame}")))?;
    let (size, native) = if jpegls {
        decode_jpegls(data, bits)?
    } else {
        decode_jpeg12(data)?
    };
    let expected = (int(obj, tags::COLUMNS), int(obj, tags::ROWS));
    if expected != (Some(size.0), Some(size.1)) {
        return Err(Error(format!(
            "the image is {} by {}, not the size the file says",
            size.0, size.1
        )));
    }
    Ok(Some(native))
}

type Size = (u32, u32);

fn decode_jpeg12(jpeg: &[u8]) -> Result<(Size, Native)> {
    let fixed = fix_spectral_end(jpeg);
    let decoder = j2k_jpeg::Decoder::new(fixed.as_deref().unwrap_or(jpeg))
        .map_err(|e| Error(format!("reading the JPEG header: {e}")))?;
    let info = decoder.info();
    if info.bit_depth != 12 {
        return Err(Error(format!(
            "a {}-bit JPEG where 12 bits were expected",
            info.bit_depth
        )));
    }
    let (samples_per_pixel, format) = if info.color_space == j2k_jpeg::ColorSpace::Grayscale {
        (1, PixelFormat::Gray16)
    } else {
        (3, PixelFormat::Rgb16)
    };
    let size = info.dimensions;
    // Little-endian samples on the (little-endian) machines Patina runs on.
    let (bytes, _) = decoder
        .decode_request(j2k_jpeg::DecodeRequest::full(format))
        .map_err(|e| Error(format!("decoding 12-bit JPEG: {e}")))?;
    Ok((
        size,
        Native {
            bytes,
            samples_per_pixel,
            converted_to_rgb: samples_per_pixel == 3,
        },
    ))
}

fn decode_jpegls(data: &[u8], bits_allocated: u32) -> Result<(Size, Native)> {
    use j2k_jpegls::DecodedSamples;
    let image = j2k_jpegls::Decoder::new(data)
        .and_then(|d| d.decode())
        .map_err(|e| Error(format!("decoding JPEG-LS: {e}")))?;
    let bytes = match (image.samples, bits_allocated) {
        (DecodedSamples::U8(v), 8) => v,
        (DecodedSamples::U8(v), 16) => v.into_iter().flat_map(|s| [s, 0]).collect(),
        (DecodedSamples::U16(v), 16) => v.into_iter().flat_map(u16::to_le_bytes).collect(),
        _ => {
            return Err(Error(format!(
                "{}-bit JPEG-LS in {bits_allocated} allocated bits",
                image.bit_depth
            )));
        }
    };
    Ok((
        (image.width, image.height),
        Native {
            bytes,
            samples_per_pixel: image.components.into(),
            converted_to_rgb: false,
        },
    ))
}

fn int(obj: &DefaultDicomObject, tag: Tag) -> Option<u32> {
    obj.get(tag)?.to_int().ok()
}

fn frame_count(obj: &DefaultDicomObject) -> u32 {
    int(obj, tags::NUMBER_OF_FRAMES).unwrap_or(1).max(1)
}

/// Each frame's bitstream: one fragment per frame, all fragments for a
/// single frame, or fragments grouped by the Basic Offset Table. Borrowed
/// where a frame is one fragment, so taking one frame of many is cheap.
pub fn encapsulated_frames(obj: &DefaultDicomObject) -> Result<Vec<Cow<'_, [u8]>>> {
    let e = obj
        .element(tags::PIXEL_DATA)
        .map_err(|_| Error("the instance has no pixel data".into()))?;
    let fragments = e
        .value()
        .fragments()
        .ok_or_else(|| Error("compressed pixel data is not encapsulated".into()))?;
    let offsets = e.value().offset_table().unwrap_or(&[]);
    let count = frame_count(obj) as usize;
    if count == 1 {
        return Ok(vec![Cow::Owned(fragments.concat())]);
    }
    if fragments.len() == count {
        return Ok(fragments.iter().map(|f| Cow::from(f.as_slice())).collect());
    }
    if offsets.len() != count {
        return Err(Error(format!(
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
    Ok(out.into_iter().map(Cow::Owned).collect())
}

/// Some encoders (old GE scanners among them, and pydicom's JPEG-lossy.dcm
/// sample) write a sequential scan's spectral selection end as 0 instead of
/// 63. IJG libjpeg 6b, which most DICOM toolkits use, ignores the value;
/// j2k-jpeg, like libjpeg-turbo 3, refuses the scan. Returns a copy with 63 written in, or
/// `None` when the bitstream needs no change.
fn fix_spectral_end(jpeg: &[u8]) -> Option<Vec<u8>> {
    let mut i = 2; // after SOI
    let mut sequential = false;
    while i + 4 <= jpeg.len() {
        if jpeg[i] != 0xFF {
            return None;
        }
        let marker = jpeg[i + 1];
        if marker == 0xFF {
            i += 1; // fill byte
            continue;
        }
        let len = usize::from(u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]));
        match marker {
            0xC0 | 0xC1 => sequential = true,
            0xDA => {
                // Ls, Ns, Ns x (Cs, Td/Ta), Ss, Se, Ah/Al.
                let ns = usize::from(*jpeg.get(i + 4)?);
                let ss = i + 5 + 2 * ns;
                if sequential && len == 6 + 2 * ns && jpeg.get(ss..ss + 3)? == [0, 0, 0] {
                    let mut out = jpeg.to_vec();
                    out[ss + 1] = 63;
                    return Some(out);
                }
                return None;
            }
            _ => {}
        }
        i += 2 + len;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_63_where_a_sequential_scan_says_0() {
        // SOI, SOF1 (one component), SOS with Ss=0 Se=0 Ah/Al=0.
        let sof = [0xFF, 0xC1, 0, 11, 12, 0, 8, 0, 8, 1, 1, 0x11, 0];
        let sos = [0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 0, 0];
        let jpeg = [&[0xFF, 0xD8][..], &sof, &sos, &[0x12, 0x34]].concat();
        let fixed = fix_spectral_end(&jpeg).expect("changed");
        assert_eq!(fixed.len(), jpeg.len());
        assert_eq!(fixed[2 + sof.len() + 8], 63);
        assert!(fix_spectral_end(&fixed).is_none(), "nothing more to fix");
        // A progressive scan's 0 is right as it is.
        let mut progressive = jpeg.clone();
        progressive[3] = 0xC2;
        assert!(fix_spectral_end(&progressive).is_none());
    }
}
