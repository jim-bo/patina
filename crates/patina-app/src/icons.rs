//! Phosphor icons (regular weight) used in the UI. [`crate::theme`]
//! installs the font as the [`FAMILY`] family; use [`icon`] for an icon on
//! its own and [`with_label`] for an icon before text. Codepoints are from
//! `@phosphor-icons/web` 2.1.

use egui::{FontFamily, FontId, RichText, WidgetText, text::LayoutJob};

/// The font family holding the icons.
pub const FAMILY: &str = "phosphor";

pub const HAND: &str = "\u{e298}";
pub const RECTANGLE: &str = "\u{e3f0}";
pub const CIRCLE: &str = "\u{e18a}";
pub const LINE_SEGMENT: &str = "\u{e6d2}";
pub const POLYGON: &str = "\u{e6d0}";
pub const PATH: &str = "\u{e39c}";
pub const PAINT_BRUSH: &str = "\u{e6f0}";
pub const MAGIC_WAND: &str = "\u{e6b6}";
pub const MAP_PIN: &str = "\u{e316}";
pub const SELECTION: &str = "\u{e69a}";
pub const EYE: &str = "\u{e220}";
pub const PAINT_BUCKET: &str = "\u{e392}";
pub const TEXT_AA: &str = "\u{e6ee}";
pub const INFO: &str = "\u{e2ce}";
pub const WARNING: &str = "\u{e4e0}";
pub const CHECK: &str = "\u{e182}";
pub const CARET_DOUBLE_LEFT: &str = "\u{e128}";
pub const CARET_DOUBLE_RIGHT: &str = "\u{e12a}";
pub const CARET_DOWN: &str = "\u{e136}";
pub const CARET_LEFT: &str = "\u{e138}";
pub const CARET_RIGHT: &str = "\u{e13a}";
pub const HOUSE: &str = "\u{e2c2}";
pub const FOLDERS: &str = "\u{e260}";
pub const MICROSCOPE: &str = "\u{ec7a}";
pub const DATABASE: &str = "\u{e1de}";
pub const LIST_CHECKS: &str = "\u{eadc}";
pub const GEAR: &str = "\u{e270}";
pub const QUESTION: &str = "\u{e3e8}";
pub const STACK: &str = "\u{e466}";
pub const IMAGE: &str = "\u{e2ca}";
pub const COLUMNS: &str = "\u{e546}";
pub const CHART_SCATTER: &str = "\u{eaac}";
pub const FRAME_CORNERS: &str = "\u{e626}";
pub const CHECK_SQUARE: &str = "\u{e186}";
pub const SLIDERS_HORIZONTAL: &str = "\u{e434}";

fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(FAMILY.into()))
}

/// An icon on its own, a little larger than body text.
pub fn icon(code: &str) -> RichText {
    RichText::new(code).font(font(16.0))
}

/// An icon followed by a label, in the widget's own text colour (which
/// changes when the widget is selected or hovered).
pub fn with_label(ui: &egui::Ui, code: &str, label: &str) -> WidgetText {
    let mut job = LayoutJob::default();
    let color = egui::Color32::PLACEHOLDER;
    let body = egui::TextStyle::Button.resolve(ui.style());
    job.append(
        code,
        0.0,
        egui::TextFormat::simple(font(body.size + 1.0), color),
    );
    job.append(label, 5.0, egui::TextFormat::simple(body, color));
    job.into()
}

/// A label followed by a small down caret, for buttons that open a menu.
pub fn with_caret(ui: &egui::Ui, label: &str) -> WidgetText {
    let mut job = LayoutJob::default();
    let color = egui::Color32::PLACEHOLDER;
    let body = egui::TextStyle::Button.resolve(ui.style());
    job.append(label, 0.0, egui::TextFormat::simple(body.clone(), color));
    job.append(
        CARET_DOWN,
        4.0,
        egui::TextFormat::simple(font(body.size - 2.0), color),
    );
    job.into()
}

/// A menu label with a tick column: a check mark when `on`, the same
/// space left empty when not, so toggles line up.
pub fn ticked(ui: &egui::Ui, on: bool, label: &str) -> WidgetText {
    let mut job = LayoutJob::default();
    let body = egui::TextStyle::Button.resolve(ui.style());
    let tick = if on {
        egui::Color32::PLACEHOLDER
    } else {
        egui::Color32::TRANSPARENT
    };
    job.append(CHECK, 0.0, egui::TextFormat::simple(font(body.size), tick));
    job.append(
        label,
        6.0,
        egui::TextFormat::simple(body, egui::Color32::PLACEHOLDER),
    );
    job.into()
}
