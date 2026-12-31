//! Cell detection and measurement for Patina.
//!
//! * [`model`]: model cards and the folders models are found in.
//! * [`stardist_net`] and [`cpsam`]: the StarDist U-Net and Cellpose-SAM,
//!   built from the Keras and PyTorch weights files their authors publish.
//! * [`net`]: the [`net::Network`] trait and an ONNX implementation on
//!   tract (pure Rust, nothing to install).
//! * [`stardist`]: StarDist polygons and non-maximum suppression.
//! * [`kongnet`] and [`kongnet_cells`]: KongNet, which finds nuclei on H&E
//!   and the type of cell each belongs to, from its authors' PyTorch file.
//! * [`mult`]: products of large matrices on the processor.
//! * [`measure`]: cell expansion, shape and intensity measurements, H&E
//!   colour deconvolution.
//! * [`compartments`]: nucleus, cytoplasm, membrane and cell intensity of
//!   existing cells, at any resolution (the multiplex phase).
//! * [`detect`]: [`StarDistDetector`], which tiles a region, runs the
//!   network on worker threads with progress and cancel, and returns
//!   measured cells. It implements [`patina_core::Detector`], the trait
//!   extensions implement too.
//! * [`threshold`]: [`threshold::ThresholdDetector`], nuclei by
//!   haematoxylin threshold, built in and needing no model.
//! * [`trident`]: reads (and corrects) the output folder of Trident.
//! * [`dinov2`]: a pretrained network tissue classifiers learn from.
//! * [`timm`]: pathology networks that describe tiles: UNI2-h, CONCH v1.5.
//! * [`cellpose`] and [`detect_cellpose`]: Cellpose's flow following and
//!   mask step, ported from Python, and [`CellposeDetector`] for whole
//!   cells.
//!
//! Models are not bundled, and Patina hosts none: [`fetch::install`]
//! downloads each model's weights from where its authors publish them
//! (with a checksum check) into [`model::user_model_dir`], inside the data
//! folder the person can choose. [`stardist_net`] and [`cpsam`] build the
//! networks from those files as published, with candle.

pub mod cellpose;
pub mod compartments;
pub mod cpsam;
pub mod detect;
pub mod detect_cellpose;
pub mod device;
pub mod dinov2;
pub mod embed;
mod empty;
pub mod fetch;
pub mod fluorescence;
pub mod hdf5;
pub use patina_types::image;
pub mod kongnet;
pub mod kongnet_cells;
mod kongnet_cpu;
pub mod measure;
pub mod memory;
pub mod model;
pub mod mult;
pub mod net;
pub mod stardist;
pub mod stardist_net;
pub mod threshold;
pub mod timm;
pub mod training;
pub mod trident;
pub mod visium_hd;
pub mod xenium;

pub use detect::StarDistDetector;
pub use detect_cellpose::CellposeDetector;
pub use model::{ModelCard, data_dir, find_models, model_dirs, set_data_dir, user_model_dir};

use std::sync::Arc;

use patina_core::Detector;

/// A detector for every model card found in [`model_dirs`].
pub fn installed_detectors() -> Vec<Arc<dyn Detector>> {
    detectors_in(&model_dirs())
}

/// A detector for each StarDist, KongNet or Cellpose model card in these folders,
/// then the built-in [`threshold::ThresholdDetector`], which needs no
/// model.
pub fn detectors_in(dirs: &[std::path::PathBuf]) -> Vec<Arc<dyn Detector>> {
    let mut list: Vec<Arc<dyn Detector>> = find_models(dirs)
        .into_iter()
        .filter_map(|c| match c.kind.as_str() {
            "stardist" | "kongnet" => Some(Arc::new(StarDistDetector::new(c)) as Arc<dyn Detector>),
            "cellpose" => Some(Arc::new(CellposeDetector::new(c)) as Arc<dyn Detector>),
            _ => None,
        })
        .collect();
    list.push(Arc::new(threshold::ThresholdDetector));
    list
}
