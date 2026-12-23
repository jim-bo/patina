//! Shared set-up for dialogs: they open in the middle of the window (not
//! over the menus at the top left), can still be dragged, and Escape closes
//! them as Cancel would.

use egui::{Align2, Key, Modifiers};

/// A dialog window, centred when it first opens.
pub fn window<'a>(title: impl Into<egui::WidgetText>, ctx: &egui::Context) -> egui::Window<'a> {
    egui::Window::new(title)
        .collapsible(false)
        .pivot(Align2::CENTER_CENTER)
        .default_pos(room(ctx).center())
        .constrain_to(room(ctx))
}

fn kept_id() -> egui::Id {
    egui::Id::unique("dialog-kept-clear")
}

/// Keep dialogs off the bottom `height` points of the window: a guided
/// demo's card is there, and says what to do in the dialog.
#[cfg(not(target_arch = "wasm32"))]
pub fn keep_clear(ctx: &egui::Context, height: f32) {
    ctx.data_mut(|d| d.insert_temp(kept_id(), height));
}

/// The part of the window dialogs may use.
pub fn room(ctx: &egui::Context) -> egui::Rect {
    let mut r = ctx.content_rect();
    r.max.y -= ctx.data(|d| d.get_temp::<f32>(kept_id())).unwrap_or(0.0);
    r
}

/// True once if Escape was pressed this frame; the key is used up, so the
/// Escape shortcut (cancel drawing, clear the selection) does not also run.
pub fn escape(ctx: &egui::Context) -> bool {
    ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
}
