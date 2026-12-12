//! Local slide files for Patina.
//!
//! [`open`] picks a backend and returns it as a [`TileSource`]. Today the
//! only backend is [wsi-rs](https://github.com/frames-sg/wsi-rs), a pure-Rust
//! reader. The plan keeps an openslide-rs backend as a fallback behind a
//! Cargo feature if wsi-rs mis-reads a format; it is not written yet, because
//! wsi-rs opens the Phase 0 test slide on all three platforms.

use std::path::Path;
use std::sync::Arc;

use patina_core::{PatinaError, Result, TileSource};

mod ome_zarr;
mod wsi;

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
    Ok(Arc::new(WsiSlide::open(path)?))
}
