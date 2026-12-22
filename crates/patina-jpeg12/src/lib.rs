//! 12-bit JPEG (DICOM's lossy JPEG Extended, 1.2.840.10008.1.2.4.51),
//! which DICOM-rs's pure-Rust JPEG decoder refuses, decoded with
//! libjpeg-turbo's 12-bit TurboJPEG API. patina-dicom-store uses it with
//! its `c-codecs` feature.
#![allow(unsafe_code)]

use std::ffi::CStr;

use turbojpeg_sys as tj;

/// Why a bitstream could not be decoded.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Error(String);

pub type Result<T> = std::result::Result<T, Error>;

/// A decoded image: samples (12 bits in each u16), interleaved.
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub samples_per_pixel: u16,
    pub samples: Vec<u16>,
}

struct Handle(tj::tjhandle);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle came from tj3Init and is destroyed once.
        unsafe { tj::tj3Destroy(self.0) }
    }
}

impl Handle {
    fn error(&self, what: &str) -> Error {
        // SAFETY: tj3GetErrorStr returns a NUL-terminated string owned by
        // the handle, valid until the next call on it.
        let msg = unsafe { CStr::from_ptr(tj::tj3GetErrorStr(self.0)) };
        Error(format!("{what}: {}", msg.to_string_lossy()))
    }

    fn get(&self, param: tj::TJPARAM) -> i32 {
        // SAFETY: a valid handle and a parameter the library defines.
        unsafe { tj::tj3Get(self.0, param as i32) }
    }
}

/// Decode one 12-bit JPEG bitstream.
pub fn decode(jpeg: &[u8]) -> Result<Decoded> {
    let fixed = fix_spectral_end(jpeg);
    let jpeg = fixed.as_deref().unwrap_or(jpeg);
    // SAFETY: tj3Init has no preconditions; a null handle means failure.
    let h = unsafe { tj::tj3Init(tj::TJINIT_TJINIT_DECOMPRESS as i32) };
    if h.is_null() {
        return Err(Error("libjpeg-turbo could not start".into()));
    }
    let h = Handle(h);
    // SAFETY: the buffer and its length come from one slice.
    if unsafe { tj::tj3DecompressHeader(h.0, jpeg.as_ptr(), jpeg.len() as _) } != 0 {
        return Err(h.error("reading the JPEG header"));
    }
    let width = h.get(tj::TJPARAM_TJPARAM_JPEGWIDTH);
    let height = h.get(tj::TJPARAM_TJPARAM_JPEGHEIGHT);
    let precision = h.get(tj::TJPARAM_TJPARAM_PRECISION);
    if width <= 0 || height <= 0 {
        return Err(Error("a JPEG frame with no size".into()));
    }
    if precision != 12 {
        return Err(Error(format!(
            "a {precision}-bit JPEG where 12 bits were expected"
        )));
    }
    let gray = h.get(tj::TJPARAM_TJPARAM_SUBSAMP) == tj::TJSAMP_TJSAMP_GRAY;
    let (spp, format) = if gray {
        (1u16, tj::TJPF_TJPF_GRAY)
    } else {
        (3, tj::TJPF_TJPF_RGB)
    };
    let mut out = vec![0i16; width as usize * height as usize * spp as usize];
    // SAFETY: `out` holds width x height pixels of `spp` samples, the size
    // tj3Decompress12 writes with pitch 0 (rows packed) in this format.
    let r = unsafe {
        tj::tj3Decompress12(
            h.0,
            jpeg.as_ptr(),
            jpeg.len() as _,
            out.as_mut_ptr(),
            0,
            format,
        )
    };
    if r != 0 {
        return Err(h.error("decoding 12-bit JPEG"));
    }
    Ok(Decoded {
        width: width as u32,
        height: height as u32,
        samples_per_pixel: spp,
        samples: out.into_iter().map(|s| s as u16).collect(),
    })
}

/// Encode 12-bit grey samples (each below 4096) as a 12-bit JPEG at the
/// given quality (1 to 100). For tests: Patina stores files as they come
/// and never re-encodes them.
pub fn encode_gray(width: u32, height: u32, samples: &[u16], quality: u8) -> Result<Vec<u8>> {
    if samples.len() != width as usize * height as usize {
        return Err(Error("samples do not fill the image".into()));
    }
    // SAFETY: tj3Init has no preconditions; a null handle means failure.
    let h = unsafe { tj::tj3Init(tj::TJINIT_TJINIT_COMPRESS as i32) };
    if h.is_null() {
        return Err(Error("libjpeg-turbo could not start".into()));
    }
    let h = Handle(h);
    let src: Vec<i16> = samples.iter().map(|&s| s as i16).collect();
    // SAFETY: a valid handle and parameters the library defines.
    let set = unsafe {
        tj::tj3Set(h.0, tj::TJPARAM_TJPARAM_QUALITY as i32, i32::from(quality)) != 0
            || tj::tj3Set(
                h.0,
                tj::TJPARAM_TJPARAM_SUBSAMP as i32,
                tj::TJSAMP_TJSAMP_GRAY,
            ) != 0
    };
    if set {
        return Err(h.error("setting up the encoder"));
    }
    let mut buf: *mut u8 = std::ptr::null_mut();
    let mut size = 0;
    // SAFETY: `src` holds width x height grey samples, packed (pitch 0);
    // the library allocates `buf`, freed below with tj3Free.
    let r = unsafe {
        tj::tj3Compress12(
            h.0,
            src.as_ptr(),
            width as i32,
            0,
            height as i32,
            tj::TJPF_TJPF_GRAY,
            &mut buf,
            &mut size,
        )
    };
    if r != 0 || buf.is_null() {
        return Err(h.error("encoding 12-bit JPEG"));
    }
    // SAFETY: on success `buf` holds `size` bytes, freed once after the copy.
    let out = unsafe {
        let v = std::slice::from_raw_parts(buf, size as usize).to_vec();
        tj::tj3Free(buf.cast());
        v
    };
    Ok(out)
}

/// Some encoders (old GE scanners among them, and pydicom's JPEG-lossy.dcm
/// sample) write a sequential scan's spectral selection end as 0 instead of
/// 63. IJG libjpeg 6b, which most DICOM toolkits use, ignores the value;
/// libjpeg-turbo 3 refuses the scan. Returns a copy with 63 written in, or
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
    fn round_trips_12_bit_samples() {
        let (w, h) = (64u32, 48u32);
        let samples: Vec<u16> = (0..w * h)
            .map(|i| ((i % w) * 60 + (i / w) * 3) as u16)
            .collect();
        let jpeg = encode_gray(w, h, &samples, 100).unwrap();
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
        let d = decode(&jpeg).unwrap();
        assert_eq!((d.width, d.height, d.samples_per_pixel), (w, h, 1));
        let worst = d
            .samples
            .iter()
            .zip(&samples)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 8, "within a few levels of 4096, was {worst}");
        assert!(decode(b"not a jpeg").is_err());
    }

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
