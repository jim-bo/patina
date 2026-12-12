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

mod wsi;

pub use wsi::WsiSlide;

/// File extensions the default backend can try to open, lower case.
pub fn supported_extensions() -> &'static [&'static str] {
    wsi_rs::BUILTIN_SLIDE_CANDIDATE_EXTENSIONS
}

/// Open a slide file with the default backend.
pub fn open(path: impl AsRef<Path>) -> Result<Arc<dyn TileSource>> {
    let path = path.as_ref();
    if !path.exists() {
        return Err(PatinaError::NotFound(path.display().to_string()));
    }
    Ok(Arc::new(WsiSlide::open(path)?))
}
