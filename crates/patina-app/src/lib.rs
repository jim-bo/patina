//! The Patina viewer as a library, so the desktop binary and a future browser
//! build share it.

mod loader;
mod viewer;

pub use viewer::{StartOptions, ViewerApp};
