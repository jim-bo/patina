//! Cell detection and measurement for Patina.
//!
//! * [`model`]: model cards and the folders models are found in.
//! * [`net`]: the [`net::Network`] trait and an ONNX implementation on
//!   tract (pure Rust, nothing to install).
//! * [`stardist`]: StarDist polygons and non-maximum suppression.
//! * [`measure`]: cell expansion, shape and intensity measurements, H&E
//!   colour deconvolution.
//! * [`compartments`]: nucleus, cytoplasm, membrane and cell intensity of
//!   existing cells, at any resolution (the multiplex phase).
//! * [`detect`]: [`StarDistDetector`], which tiles a region, runs the
//!   network on worker threads with progress and cancel, and returns
//!   measured cells. It implements [`patina_core::Detector`], the trait
//!   extensions implement too.
//!
//! Models are not bundled. [`fetch::install`] downloads them (with a
//! checksum check) into [`model::user_model_dir`], inside the data folder
//! the person can choose; `scripts/export-stardist-onnx.py` makes them.

pub mod compartments;
pub mod detect;
pub mod fetch;
pub mod image;
pub mod measure;
pub mod memory;
pub mod model;
pub mod net;
pub mod stardist;

pub use detect::StarDistDetector;
pub use model::{ModelCard, data_dir, find_models, model_dirs, set_data_dir, user_model_dir};

use std::sync::Arc;

use patina_core::Detector;

/// A detector for every model card found in [`model_dirs`].
pub fn installed_detectors() -> Vec<Arc<dyn Detector>> {
    detectors_in(&model_dirs())
}

/// A detector for each StarDist model card in these folders.
pub fn detectors_in(dirs: &[std::path::PathBuf]) -> Vec<Arc<dyn Detector>> {
    find_models(dirs)
        .into_iter()
        .filter(|c| c.kind == "stardist")
        .map(|c| Arc::new(StarDistDetector::new(c)) as Arc<dyn Detector>)
        .collect()
}
