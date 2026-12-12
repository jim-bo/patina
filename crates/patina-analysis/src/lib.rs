//! Cell detection and measurement for Patina.
//!
//! * [`model`]: model cards and the folders models are found in.
//! * [`net`]: the [`net::Network`] trait and an ONNX implementation on
//!   tract (pure Rust, nothing to install).
//! * [`stardist`]: StarDist polygons and non-maximum suppression.
//! * [`measure`]: cell expansion, shape and intensity measurements, H&E
//!   colour deconvolution.
//! * [`detect`]: [`StarDistDetector`], which tiles a region, runs the
//!   network on worker threads with progress and cancel, and returns
//!   measured cells. It implements [`patina_core::Detector`], the trait
//!   extensions implement too.
//! * [`cellpose`] and [`detect_cellpose`]: Cellpose's flow following and
//!   mask step, ported from Python, and [`CellposeDetector`] for whole
//!   cells.
//!
//! Models are not bundled. [`fetch::install`] downloads them (with a
//! checksum check) into [`model::user_model_dir`], inside the data folder
//! the person can choose; `scripts/export-stardist-onnx.py` and
//! `scripts/export-cellpose-onnx.py` make them.

pub mod cellpose;
pub mod detect;
pub mod detect_cellpose;
pub mod fetch;
pub mod image;
pub mod measure;
pub mod memory;
pub mod model;
pub mod net;
pub mod stardist;

pub use detect::StarDistDetector;
pub use detect_cellpose::CellposeDetector;
pub use model::{ModelCard, data_dir, find_models, model_dirs, set_data_dir, user_model_dir};

use std::sync::Arc;

use patina_core::Detector;

/// A detector for every model card found in [`model_dirs`].
pub fn installed_detectors() -> Vec<Arc<dyn Detector>> {
    detectors_in(&model_dirs())
}

/// A detector for each StarDist or Cellpose model card in these folders.
pub fn detectors_in(dirs: &[std::path::PathBuf]) -> Vec<Arc<dyn Detector>> {
    find_models(dirs)
        .into_iter()
        .filter_map(|c| match c.kind.as_str() {
            "stardist" => Some(Arc::new(StarDistDetector::new(c)) as Arc<dyn Detector>),
            "cellpose" => Some(Arc::new(CellposeDetector::new(c)) as Arc<dyn Detector>),
            _ => None,
        })
        .collect()
}
