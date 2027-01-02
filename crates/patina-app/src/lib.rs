//! The Patina viewer as a library, so the desktop binary and a future browser
//! build share it.

#[cfg(not(target_arch = "wasm32"))]
pub mod access;
mod actions;
mod ago;
mod analysis;
#[cfg(not(target_arch = "wasm32"))]
mod anatomy;
mod annotate;
mod ask;
mod automation;
#[cfg(not(target_arch = "wasm32"))]
mod awake;
mod blackout;
mod builtin;
mod case_view;
#[cfg(not(target_arch = "wasm32"))]
mod catalog;
#[cfg(not(target_arch = "wasm32"))]
pub mod catalog_add;
mod cell_sets;
mod cells_afar;
mod cells_small;
mod channel_views;
mod channels_ui;
#[cfg(not(target_arch = "wasm32"))]
pub mod claude_kit;
mod clean_names;
mod clinical_cmds;
#[cfg(not(target_arch = "wasm32"))]
mod clinical_ui;
#[cfg(not(target_arch = "wasm32"))]
pub mod clusters;
mod compare_cmds;
mod decode;
mod dialog;
mod explore;
mod explore_ui;
mod extensions;
#[cfg(not(target_arch = "wasm32"))]
mod features;
#[cfg(not(target_arch = "wasm32"))]
mod figure;
mod genes;
pub mod groups_ui;
#[cfg(not(target_arch = "wasm32"))]
mod guide;
mod help;
#[cfg(not(target_arch = "wasm32"))]
mod here;
mod home_ui;
mod icons;
mod in_page;
#[cfg(not(target_arch = "wasm32"))]
mod keychain;
mod layer_info;
mod lens;
#[cfg(not(target_arch = "wasm32"))]
mod links;
mod loader;
#[cfg(not(target_arch = "wasm32"))]
mod local_workflows;
#[cfg(target_os = "macos")]
mod macos;
pub mod mcp;
#[cfg(not(target_arch = "wasm32"))]
mod methods;
#[cfg(not(target_arch = "wasm32"))]
mod models;
mod multiplex;
mod multiplex_ui;
mod nav;
mod notes;
mod objects;
mod outlines;
mod overview;
#[cfg(not(target_arch = "wasm32"))]
pub mod own_account;
mod palette;
pub(crate) mod patients_ui;
#[cfg(not(target_arch = "wasm32"))]
mod phi;
#[cfg(not(target_arch = "wasm32"))]
mod pixels;
mod predictions;
mod prefs;
mod project;
mod project_cmds;
mod project_tabs;
mod project_ui;
#[cfg(not(target_arch = "wasm32"))]
mod qc_ui;
mod readout;
#[cfg(not(target_arch = "wasm32"))]
pub mod relay;
mod render;
#[cfg(not(target_arch = "wasm32"))]
mod review;
mod review_mode;
#[cfg(not(target_arch = "wasm32"))]
mod scans;
mod searched;
mod series;
mod series_left;
mod series_marks;
mod series_names;
mod series_outlines;
mod series_web;
mod server_analysis;
mod server_cmds;
mod servers;
mod share_ui;
mod short_names;
#[cfg(not(target_arch = "wasm32"))]
mod slide_cells_ui;
pub mod spatial;
pub mod spatial_ui;
#[cfg(not(target_arch = "wasm32"))]
mod study;
#[cfg(not(target_arch = "wasm32"))]
mod study_ui;
mod terms_ui;
mod theme;
mod toasts;
mod together;
#[cfg(not(target_arch = "wasm32"))]
mod transcripts;
#[cfg(not(target_arch = "wasm32"))]
mod trident;
mod viewer;
mod wand;
mod work_cmds;
mod work_ui;
mod workflows_ui;

/// The app icon, 1024 px PNG (brand/icons/app-icon-mac.svg): the window's
/// icon and the picture in About.
pub const APP_ICON: &[u8] = include_bytes!("../../../packaging/icons/patina.png");

pub use actions::Source;
pub use automation::{Cmd as AutomationCmd, Toggle, parse_script};
pub use builtin::Builtins;
#[cfg(target_os = "macos")]
pub use macos::install_open_files_handler;
pub use project::default_config_dir;
/// Live sync notes, as the viewer relay hands them over (for tests).
#[doc(hidden)]
pub use project::{Changed, note_changed, take_changed};
#[cfg(all(not(target_arch = "wasm32"), feature = "headless"))]
mod headless;
#[cfg(all(not(target_arch = "wasm32"), feature = "headless"))]
pub use headless::{record_guide, run_headless};
#[cfg(not(target_arch = "wasm32"))]
pub use viewer::profile_name;
pub use viewer::{
    AgentSender, Approval, PageState, Reply, StartOptions, ViewerApp, automation_failed,
};
#[cfg(target_arch = "wasm32")]
pub mod web;
