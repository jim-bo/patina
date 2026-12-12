//! The Patina viewer as a library, so the desktop binary and a future browser
//! build share it.

mod actions;
mod analysis;
mod annotate;
mod automation;
mod builtin;
mod channels_ui;
mod decode;
mod dialog;
mod extensions;
mod icons;
mod lens;
mod loader;
#[cfg(not(target_arch = "wasm32"))]
mod mcp;
#[cfg(not(target_arch = "wasm32"))]
mod models;
mod multiplex;
mod multiplex_ui;
mod objects;
mod overview;
mod prefs;
mod project;
#[cfg(not(target_arch = "wasm32"))]
mod project_cmds;
mod project_ui;
mod readout;
mod render;
#[cfg(not(target_arch = "wasm32"))]
mod server_cmds;
#[cfg(not(target_arch = "wasm32"))]
mod servers;
#[cfg(not(target_arch = "wasm32"))]
mod study;
#[cfg(not(target_arch = "wasm32"))]
mod study_ui;
mod theme;
mod toasts;
mod viewer;
mod wand;

pub use actions::Source;
pub use automation::{Cmd as AutomationCmd, Toggle, parse_script};
pub use builtin::Builtins;
pub use project::default_config_dir;
#[cfg(all(not(target_arch = "wasm32"), feature = "headless"))]
mod headless;
#[cfg(all(not(target_arch = "wasm32"), feature = "headless"))]
pub use headless::run_headless;
pub use viewer::{StartOptions, ViewerApp, automation_failed};
