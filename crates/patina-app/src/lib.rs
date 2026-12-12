//! The Patina viewer as a library, so the desktop binary and a future browser
//! build share it.

mod automation;
mod builtin;
mod channels_ui;
mod decode;
mod loader;
mod overview;
mod readout;
mod render;
mod viewer;

pub use automation::{Cmd as AutomationCmd, Toggle, parse_script};
pub use builtin::Builtins;
pub use viewer::{StartOptions, ViewerApp, automation_failed};
