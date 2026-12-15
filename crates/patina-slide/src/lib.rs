//! Local slide files for Patina.
//!
//! [`open`] picks a backend and returns it as a [`TileSource`]:
//!
//! * [`OmeZarrSlide`] for OME-Zarr folders (NGFF 0.1 to 0.5).
//! * [`OmeTiffSlide`] for OME-TIFF that is multichannel, not 8-bit, or
//!   striped rather than tiled: multiplex immunofluorescence (CyCIF, CODEX)
//!   and older Bio-Formats exports, which wsi-rs rejects or can only show as
//!   RGB.
//! * [`WsiSlide`], [wsi-rs](https://github.com/frames-sg/wsi-rs), for
//!   everything else, including tiled 8-bit RGB OME-TIFF. If wsi-rs fails on
//!   an OME-TIFF, the OME-TIFF reader is used instead.
//!
//! Slides at `s3://`, `gs://` and object-store `https://` URLs are streamed
//! rather than downloaded ([`stream`]): range requests through a disk block
//! cache, read with Patina's own TIFF reader. TIFF, BigTIFF, SVS (JPEG),
//! OME-TIFF and plain pyramidal TIFF stream; other formats must be
//! downloaded first.
//!
//! The plan keeps an openslide-rs backend as a fallback behind a Cargo
//! feature if wsi-rs mis-reads a format; it is not written yet.

use std::path::Path;
use std::sync::Arc;

use patina_core::{PatinaError, Result, TileSource};

mod ome_tiff;
mod ome_zarr;
pub mod source;
pub mod stream;
mod tiff;
mod wsi;

pub use ome_tiff::OmeTiffSlide;
pub use ome_zarr::OmeZarrSlide;
pub use source::{ByteSource, FileSource, MemorySource};
pub use stream::{HttpSource, is_stream_url};
pub use tiff::{Image, RawTag, RawValue, SampleKind, Tiff};
pub use wsi::WsiSlide;

/// File extensions Patina can try to open, lower case. `zarr` is a folder.
pub fn supported_extensions() -> &'static [&'static str] {
    static EXTS: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
        let mut v = wsi_rs::BUILTIN_SLIDE_CANDIDATE_EXTENSIONS.to_vec();
        v.push("zarr");
        v
    });
    &EXTS
}

/// Open a slide file with the default backend.
pub fn open(path: impl AsRef<Path>) -> Result<Arc<dyn TileSource>> {
    let path = path.as_ref();
    if let Some(url) = path.to_str().filter(|s| is_stream_url(s)) {
        return open_url(url);
    }
    if !path.exists() {
        return Err(PatinaError::NotFound(path.display().to_string()));
    }
    if ome_zarr::is_zarr(path) {
        return Ok(Arc::new(OmeZarrSlide::open(path)?));
    }
    if ome_tiff::is_ome_tiff(path) {
        let ome = OmeTiffSlide::open(path)?;
        if ome.is_tiled_rgb()
            && let Ok(wsi) = WsiSlide::open(path)
        {
            return Ok(Arc::new(wsi));
        }
        return Ok(Arc::new(ome));
    }
    Ok(Arc::new(WsiSlide::open(path)?))
}

/// Stream a slide from a URL (`s3://`, `gs://` or `https://`) without
/// downloading it. See [`stream`].
pub fn open_url(url: &str) -> Result<Arc<dyn TileSource>> {
    open_source(Arc::new(HttpSource::open(url)?))
}

/// Open a slide from any byte source with Patina's own TIFF reader.
pub fn open_source(src: Arc<dyn ByteSource>) -> Result<Arc<dyn TileSource>> {
    let head = src.read_at(0, src.len().min(4) as usize)?;
    if !(head.starts_with(b"II") || head.starts_with(b"MM")) {
        return Err(PatinaError::Unsupported(format!(
            "{}: only TIFF-based slides (TIFF, SVS, OME-TIFF) can be streamed; download this one",
            src.location()
        )));
    }
    Ok(Arc::new(OmeTiffSlide::open_source(src)?))
}
