//! Outlines of anatomy on CT: organs, bones, muscles and vessels, drawn by
//! TotalSegmentator's networks on this computer's processor or
//! graphics card.
//!
//! * [`run`]: from a CT series to a DICOM Segmentation, and [`cli`], the
//!   same as `patina anatomy`.
//! * [`models`]: the two networks and where their authors publish them.
//! * [`follow`]: where a place on one CT is on another of the same patient.
//! * [`scan`]: a series laid out as the networks expect it, and back.
//! * [`engine`]: a whole scan, block by block.
//! * [`net`]: nnU-Net's two networks, built from their published weights.
//! * [`gpu`]: the networks and the engine on a graphics card.
//! * [`ops`]: what a 3D U-Net is made of: convolution, normalisation,
//!   doubling and halving of a map.

pub mod cli;
pub mod engine;
pub mod follow;
pub mod gpu;
pub mod models;
pub mod net;
pub mod ops;
pub mod run;
pub mod scan;
mod structures;

pub use structures::{Structure, structures};
