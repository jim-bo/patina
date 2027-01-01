//! The AppKit calls the Patina desktop app makes that need `unsafe`: the
//! workspace forbids unsafe code everywhere else, so they are kept here,
//! small and each with its SAFETY note.
//!
//! - [`install_open_files_handler`]: slides and projects opened from Finder
//!   (double-click, Open With) or dropped on the Dock icon,
//!   and `patina://` links followed in a browser.
//! - [`pasteboard_text`]: the text on the general pasteboard, for Paste
//!   from the native Edit menu into a text field.
//! - [`pasteboard_change_count`]: whether something newer was put there.
//! - [`accent_color`]: the accent colour chosen in System Settings.
//! - [`use_dark_appearance`]: dark native menus and dialogs, to match.
//! - [`Activity`]: work is under way, so macOS is not to slow the app down
//!   while its window can't be seen.
//!
//! On other systems every function is a no-op.

#[cfg(target_os = "macos")]
mod imp;

#[cfg(target_os = "macos")]
pub use imp::*;

#[cfg(not(target_os = "macos"))]
mod imp_other {
    use std::path::PathBuf;

    pub fn install_open_files_handler(_on_open: Box<dyn Fn(Vec<PathBuf>) + Send + Sync>) -> bool {
        false
    }

    pub fn pasteboard_text() -> Option<String> {
        None
    }

    pub fn pasteboard_change_count() -> i64 {
        0
    }

    pub fn accent_color() -> Option<[u8; 3]> {
        None
    }

    pub fn use_dark_appearance() {}

    pub struct Activity(());

    impl Activity {
        pub fn begin(_reason: &str) -> Self {
            Self(())
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub use imp_other::*;
