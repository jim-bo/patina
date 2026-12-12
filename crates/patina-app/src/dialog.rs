//! Shared set-up for dialogs: they open in the middle of the window (not
//! over the menus at the top left), can still be dragged, and Escape closes
//! them as Cancel would.

use egui::{Align2, Key, Modifiers};

/// A dialog window, centred when it first opens.
pub fn window<'a>(title: impl Into<egui::WidgetText>, ctx: &egui::Context) -> egui::Window<'a> {
    egui::Window::new(title)
        .collapsible(false)
        .pivot(Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
}

/// True once if Escape was pressed this frame; the key is used up, so the
/// Escape shortcut (cancel drawing, clear the selection) does not also run.
pub fn escape(ctx: &egui::Context) -> bool {
    ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
}
