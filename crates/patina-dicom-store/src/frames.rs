//! Pixel data for WADO-RS frames and rendered images.
//!
//! Frames come back as stored when the caller accepts that (`as_stored`):
//! native pixel data split per frame, or each frame's compressed bitstream
//! from the encapsulated fragments. Otherwise compressed frames are decoded
//! to native little-endian samples. Decoding uses DICOM-rs's pure-Rust
//! codecs (JPEG, RLE, deflate); JPEG-LS and JPEG 2000 need the `c-codecs`
//! feature.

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
        let d = obj
            .decode_pixel_data_frame(f - 1)
            .map_err(|e| Error::NotDicom(format!("cannot decode frame {f} ({ts}): {e}")))?;
        out.push(d.data().to_vec());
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
    let d = obj
        .decode_pixel_data_frame(frame - 1)
        .map_err(|e| Error::NotDicom(format!("cannot decode frame {frame}: {e}")))?;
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
