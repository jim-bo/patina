//! JPEG 2000 tiles, for the DICOM and Aperio readers.
//!
//! `j2k` decodes them, and `hayro-jpeg2000` the few it refuses. Some files
//! in the Imaging Data Commons have tiles whose last code block is cut
//! short, are wrapped in JP2 boxes `j2k` does not accept, or have more than
//! its 32 quality layers. OpenJPEG shows all three; so does this.

use patina_types::{PatinaError, Result};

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
    tolerant(raw, format).ok_or_else(|| bad(first))
}

/// Make a colour tile with nothing in it white, as glass is. Where an Aperio
/// scanner took no picture its files hold tiles of nothing but zeros, which
/// drew as black squares along the slide's edge. `px` is as the codestream
/// has it, before YCbCr is turned into RGB. Says whether it was one.
pub(crate) fn glass_where_empty(px: &mut [u8]) -> bool {
    let empty = px.iter().all(|&v| v == 0);
    if empty {
        px.fill(255);
    }
    empty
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

fn tolerant(raw: &[u8], format: j2k_core::PixelFormat) -> Option<(Vec<u8>, usize, usize)> {
    use hayro_jpeg2000::{DecodeSettings, DecoderContext, Image};
    let img = Image::new(raw, &DecodeSettings::default()).ok()?;
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut ctx = DecoderContext::default();
    let decoded = img.decode(&mut ctx).ok()?;
    let (channels, px) = match format {
        j2k_core::PixelFormat::Rgb8 => (3, decoded.data_u8().ok()?),
        j2k_core::PixelFormat::Gray8 => (1, decoded.data_u8().ok()?),
        // Its own 8-bit output would scale the samples; a multiplex channel
        // needs the values as stored.
        j2k_core::PixelFormat::Gray16 => {
            let [c] = decoded.components() else {
                return None;
            };
            let px = c.samples().iter();
            (
                2,
                px.flat_map(|&v| (v.round() as u16).to_le_bytes()).collect(),
            )
        }
        _ => return None,
    };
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

    /// Issue 889: both are places the scanner took no picture of.
    #[test]
    fn a_tile_without_a_picture_is_glass() {
        for raw in [
            &include_bytes!("../testdata/no-data.j2k")[..],
            &include_bytes!("../testdata/wrapped.jp2")[..],
        ] {
            let (mut px, ..) = decode(raw, j2k_core::PixelFormat::Rgb8).unwrap();
            assert!(glass_where_empty(&mut px));
            assert_eq!(mean(&px), [255; 3]);
        }
        // Real pixels, however dark, stay.
        let raw = include_bytes!("../testdata/cut-short.j2k");
        let (mut px, ..) = decode(raw, j2k_core::PixelFormat::Rgb8).unwrap();
        assert!(!glass_where_empty(&mut px));
        let mut dark = vec![0u8; 300];
        dark[150] = 1;
        assert!(!glass_where_empty(&mut dark));
        assert_eq!(dark[0], 0);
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

    #[test]
    fn reads_33_quality_layers() {
        // 64 x 64 made-up 16-bit samples, lossless in 33 quality layers, as
        // the multiplex slide of HTAN SARDANA has. Written with OpenJPEG
        // 2.5.4, which gives back the same sum and samples.
        let raw = include_bytes!("../testdata/33-layers.j2k");
        assert!(strict(raw, j2k_core::PixelFormat::Gray16).is_err());
        let (px, w, h) = decode(raw, j2k_core::PixelFormat::Gray16).unwrap();
        assert_eq!((w, h, px.len()), (64, 64, 64 * 64 * 2));
        let px: Vec<u16> = px
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        assert_eq!(px.iter().map(|&v| u64::from(v)).sum::<u64>(), 84_860_353);
        assert_eq!(px[..4], [20603, 22432, 23402, 25713]);
        assert_eq!(px[31 * 64 + 17], 13287);
    }
}
