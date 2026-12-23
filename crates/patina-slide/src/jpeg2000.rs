//! JPEG 2000 tiles, for the DICOM and Aperio readers.
//!
//! `j2k` decodes them, and `hayro-jpeg2000` the few it refuses. Some files
//! in the Imaging Data Commons have tiles whose last code block is cut
//! short, or are wrapped in JP2 boxes `j2k` does not accept. OpenJPEG shows
//! both; so does this.

use patina_core::{PatinaError, Result};

fn bad(e: impl std::fmt::Display) -> PatinaError {
    PatinaError::Backend(format!("JPEG 2000: {e}"))
}

/// The codestream inside a JP2 box wrapper; `raw` itself when it has none.
fn codestream(raw: &[u8]) -> &[u8] {
    // SOC, then the SIZ marker that must follow it.
    let at = raw
        .windows(4)
        .position(|w| w == [0xFF, 0x4F, 0xFF, 0x51])
        .unwrap_or(0);
    &raw[at..]
}

/// Decode to packed samples of `format`; returns them with their width and
/// height. The colours are the codestream's own (its multiple component
/// transform applied, nothing else).
pub(crate) fn decode(raw: &[u8], format: j2k_core::PixelFormat) -> Result<(Vec<u8>, usize, usize)> {
    let raw = codestream(raw);
    let first = match strict(raw, format) {
        Ok(d) => return Ok(d),
        Err(e) => e,
    };
    let channels = match format {
        j2k_core::PixelFormat::Rgb8 => 3,
        j2k_core::PixelFormat::Gray8 => 1,
        // The second decoder gives 8 bits.
        _ => return Err(bad(first)),
    };
    tolerant(raw, channels).ok_or_else(|| bad(first))
}

fn strict(
    raw: &[u8],
    format: j2k_core::PixelFormat,
) -> std::result::Result<(Vec<u8>, usize, usize), j2k::J2kError> {
    let mut dec = j2k::J2kDecoder::new(raw)?;
    let (w, h) = dec.info().dimensions;
    let (w, h) = (w as usize, h as usize);
    let stride = w * format.bytes_per_pixel();
    let mut px = vec![0u8; stride * h];
    dec.decode_into(&mut px, stride, format)?;
    Ok((px, w, h))
}

fn tolerant(raw: &[u8], channels: usize) -> Option<(Vec<u8>, usize, usize)> {
    use hayro_jpeg2000::{DecodeSettings, DecoderContext, Image};
    let img = Image::new(raw, &DecodeSettings::default()).ok()?;
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut ctx = DecoderContext::default();
    let px = img.decode(&mut ctx).ok()?.data_u8().ok()?;
    (px.len() == w * h * channels).then_some((px, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mean of each colour.
    fn mean(px: &[u8]) -> [u64; 3] {
        let n = (px.len() / 3) as u64;
        [0, 1, 2].map(|c| {
            px.iter()
                .skip(c)
                .step_by(3)
                .map(|&v| u64::from(v))
                .sum::<u64>()
                / n
        })
    }

    #[test]
    fn decodes_tiles_the_first_decoder_refuses() {
        // Public tiles from the Imaging Data Commons (CC BY 4.0): one of
        // rms-mutation-prediction whose last code block is cut short, and
        // an empty one of tcga-prad in a JP2 wrapper. The means are
        // OpenJPEG 2.5.4's.
        for (raw, size, want) in [
            (
                &include_bytes!("../testdata/cut-short.j2k")[..],
                240,
                [242, 242, 242],
            ),
            (
                &include_bytes!("../testdata/wrapped.jp2")[..],
                256,
                [0, 0, 0],
            ),
        ] {
            assert!(strict(raw, j2k_core::PixelFormat::Rgb8).is_err());
            let (px, w, h) = decode(raw, j2k_core::PixelFormat::Rgb8).unwrap();
            assert_eq!((w, h), (size, size));
            for (got, want) in mean(&px).into_iter().zip(want) {
                assert!(got.abs_diff(want) <= 1, "{got} {want}");
            }
        }
        assert!(decode(b"not one", j2k_core::PixelFormat::Rgb8).is_err());
    }
}
