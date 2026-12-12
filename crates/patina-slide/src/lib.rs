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
//! The plan keeps an openslide-rs backend as a fallback behind a Cargo
//! feature if wsi-rs mis-reads a format; it is not written yet.

use std::path::Path;
use std::sync::Arc;

use patina_core::{PatinaError, Result, TileSource};

mod ome_tiff;
mod ome_zarr;
mod tiff;
mod wsi;

pub use ome_tiff::OmeTiffSlide;
pub use ome_zarr::OmeZarrSlide;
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
